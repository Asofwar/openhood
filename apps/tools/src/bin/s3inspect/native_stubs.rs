use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::{BufRead, BufReader, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
};

use anyhow::{ensure, Context, Result};
use oh_formats::{clr, s3sa::ScriptAssembly};
use oh_scriptcore::codegen::generate_stubs;
use oh_scriptcore::TraceEvent;
use oh_scripthost::{ManagedValue, ScriptHost};
use serde::Deserialize;
use serde_json::Value;

const MANIFEST: &str = "OpenHood.Compat.PInvokeManifest";
pub(super) const NATIVE_MODULES: [&str; 4] = [
    "Sims3Common",
    "Sims3Common.dll",
    "UTFConnector",
    "UTFConnector.dll",
];

pub(super) fn generate(
    game_dir: &Path,
    cecil: &Path,
    compatibility: &Path,
    destination: &Path,
    output: &mut impl Write,
) -> Result<()> {
    ensure!(!destination.exists(), "output directory already exists");
    let images = read_images(game_dir)?;
    let mut expected = BTreeSet::new();
    let mut assemblies = BTreeSet::new();
    for image in &images {
        let metadata = clr::inventory(&image.image)?;
        for method in metadata.native_methods {
            let Some(module) = method.module else {
                continue;
            };
            if !NATIVE_MODULES
                .iter()
                .any(|name| name.eq_ignore_ascii_case(&module))
            {
                continue;
            }
            assemblies.insert(metadata.name.clone());
            expected.insert(ImportIdentity {
                assembly: metadata.name.clone(),
                token: method.metadata_token,
                module,
                entry_point: method.entry_point.context("import has no entry point")?,
            });
        }
    }
    ensure!(
        !expected.is_empty(),
        "no supported native import modules found"
    );
    let mut host = ScriptHost::new()?;
    host.load_legacy_assemblies(images, &fs::read(cecil)?, &fs::read(compatibility)?)?;
    let mut rows = Vec::<Value>::new();
    for name in assemblies {
        let result = host.invoke_static(
            MANIFEST,
            "Describe",
            &[ManagedValue::Bytes(name.into_bytes())],
        )?;
        let ManagedValue::Bytes(json) = result else {
            anyhow::bail!("oh-compat native manifest must return UTF-8 JSON bytes");
        };
        rows.extend(serde_json::from_slice::<Vec<Value>>(&json)?);
    }
    let manifest = serde_json::to_string(&rows)?;
    let described = serde_json::from_str::<Vec<ImportDescription>>(&manifest)?;
    let described_identities = described
        .iter()
        .map(|row| &row.identity)
        .collect::<BTreeSet<_>>();
    ensure!(
        described_identities == expected.iter().collect() && rows.len() == expected.len(),
        "Mono manifest differs from the CLI import inventory"
    );
    let generated = generate_stubs(&manifest)?;
    for module in ["Sims3Common", "UTFConnector"] {
        let suffixed = format!("{module}.dll");
        let names: BTreeSet<_> = expected
            .iter()
            .filter(|row| {
                row.module.eq_ignore_ascii_case(module)
                    || row.module.eq_ignore_ascii_case(&suffixed)
            })
            .map(|row| &row.entry_point)
            .collect();
        writeln!(output, "{module} unique entry points: {}", names.len())?;
    }
    let parent = destination
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let staging = tempfile::tempdir_in(parent).context("stage generated native files")?;
    fs::write(
        staging.path().join("native_stubs.rs"),
        generated.rust_source,
    )?;
    let mut aliases = fs::File::create(staging.path().join("native_aliases.tsv"))?;
    let symbols = generated
        .aliases
        .into_iter()
        .map(|alias| ((alias.assembly, alias.token), alias.symbol))
        .collect::<BTreeMap<_, _>>();
    let opaque = write_redirects(&mut aliases, described, &symbols)?;
    drop(aliases);
    fs::rename(staging.path(), destination).context("publish generated native files")?;
    writeln!(
        output,
        "Generated {} declarations and {} original export names",
        generated.import_count, generated.entry_point_count
    )?;
    writeln!(
        output,
        "Configured opaque reference marshaling for {opaque} declarations"
    )?;
    Ok(())
}

pub(super) fn probe(
    game_dir: &Path,
    cecil: &Path,
    compatibility: &Path,
    library: &Path,
    aliases: &Path,
    output: &mut impl Write,
) -> Result<()> {
    let trace = std::env::var_os("OPENHOOD_NATIVE_TRACE")
        .map(PathBuf::from)
        .context("set OPENHOOD_NATIVE_TRACE to the native probe log path")?;
    let before = match fs::metadata(&trace) {
        Ok(metadata) => metadata.len(),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => 0,
        Err(error) => return Err(error).context("inspect native probe trace"),
    };
    let mut host = ScriptHost::new()?;
    for module in NATIVE_MODULES {
        host.map_native_library(module, library)?;
    }
    host.load_legacy_assemblies_with_native_aliases(
        read_images(game_dir)?,
        &fs::read(cecil)?,
        &fs::read(compatibility)?,
        fs::read(aliases)?,
    )?;
    let bindings = host.resolve_mapped_native_imports()?;
    ensure!(bindings > 0, "no native imports were resolved");
    writeln!(
        output,
        "Mono resolved {bindings} native import declarations"
    )?;
    ensure!(
        host.invoke_static(
            "OpenHood.Compat.NativeProbe",
            "LightRigUpdatesWithoutScene",
            &[]
        )? == ManagedValue::Bool(true),
        "light rig updates should stay enabled without a mounted scene"
    );
    ensure!(
        host.invoke_static("OpenHood.Compat.NativeProbe", "ReferenceDefaults", &[])?
            == ManagedValue::Bool(true),
        "native reference probes returned unexpected defaults"
    );
    ensure!(
        host.invoke_static("OpenHood.Compat.NativeProbe", "BStrClosedStream", &[])?
            == ManagedValue::Bool(true),
        "native BSTR probe did not reject a closed stream"
    );
    ensure!(
        host.invoke_static("OpenHood.Compat.NativeProbe", "VideoSettings", &[])?
            == ManagedValue::Bool(true),
        "video probe failed to read independent settings arrays and a stopped recorder status"
    );
    let mut trace = BufReader::new(fs::File::open(trace).context("open native probe trace")?);
    trace.seek(SeekFrom::Start(before))?;
    let events = trace
        .lines()
        .map(|line| -> Result<TraceEvent> { Ok(serde_json::from_str(&line?)?) })
        .collect::<Result<Vec<_>>>()?;
    for (class, function) in [
        ("ScriptCore.World", "World_GetUpdateLightRigsImpl"),
        ("ScriptCore.World", "World_SetUpdateLightRigsImpl"),
        ("ScriptCore.Queries", "Query_CountObjects"),
        ("ScriptCore.Queries", "Query_GetObjects"),
    ] {
        ensure!(
            events
                .iter()
                .any(|event| event.class == class && event.function == function),
            "missing native trace event for {class}.{function}"
        );
    }
    ensure!(
        events
            .iter()
            .all(|event| event.class != "ScriptCore.UTFConnectorSimulator"),
        "UTFConnector unexpectedly emitted a trace event"
    );
    ensure!(
        events.iter().any(|event| {
            event.class == "ScriptCore.StreamHost"
                && event.function == "StreamHost_WriteStringUTF8"
                && event.arguments.get(1).and_then(Value::as_str) == Some("A\0Б")
        }),
        "missing intact BSTR argument in native trace"
    );
    for (function, count) in [
        ("VideoRecorder_GetSettings", 3),
        ("VideoRecorder_GetStatus", 1),
    ] {
        ensure!(
            events
                .iter()
                .filter(|event| {
                    event.class == "ScriptCore.VideoRecorder" && event.function == function
                })
                .count()
                == count,
            "expected {count} calls to {function} in the native trace"
        );
    }
    writeln!(output, "Installed ScriptCore light rig, opaque-reference and BSTR probes passed and appeared in the trace. UTFConnector was silent.")?;
    writeln!(
        output,
        "Installed VideoRecorder_GetSettings returned independent settings arrays and the managed facade reported a stopped recorder."
    )?;
    Ok(())
}

#[derive(Deserialize, Eq, Ord, PartialEq, PartialOrd)]
struct ImportIdentity {
    assembly: String,
    token: u32,
    module: String,
    entry_point: String,
}

#[derive(Deserialize)]
struct ImportDescription {
    #[serde(flatten)]
    identity: ImportIdentity,
    #[serde(default)]
    opaque_reference_result: bool,
    arguments: Vec<ArgumentDescription>,
}

#[derive(Deserialize)]
struct ArgumentDescription {
    #[serde(default)]
    opaque_reference: bool,
}

fn write_redirects(
    output: &mut impl Write,
    imports: Vec<ImportDescription>,
    symbols: &BTreeMap<(String, u32), String>,
) -> Result<usize> {
    let mut opaque = 0;
    for row in imports {
        let id = (row.identity.assembly, row.identity.token);
        let alias = symbols.get(&id).map_or("", String::as_str);
        let mut slots = Vec::new();
        if row.opaque_reference_result {
            slots.push("0".to_owned());
        }
        for (index, argument) in row.arguments.iter().enumerate() {
            if argument.opaque_reference {
                slots.push((index + 1).to_string());
            }
        }
        if alias.is_empty() && slots.is_empty() {
            continue;
        }
        let module = &row.identity.module;
        let entry_point = &row.identity.entry_point;
        ensure!(
            [&id.0, module, entry_point]
                .into_iter()
                .all(|value| !value.is_empty() && !value.contains(['\t', '\r', '\n'])),
            "invalid import identity in native redirect manifest"
        );
        writeln!(
            output,
            "{}\t{}\t{alias}\t{}\t{module}\t{entry_point}",
            id.0,
            id.1,
            slots.join(",")
        )?;
        opaque += usize::from(!slots.is_empty());
    }
    Ok(opaque)
}

pub(super) fn read_images(game_dir: &Path) -> Result<Vec<ScriptAssembly>> {
    oh_scripthost::read_legacy_install(game_dir, None)
}
