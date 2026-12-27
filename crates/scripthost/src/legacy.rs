use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use anyhow::{ensure, Context, Result};
use oh_formats::{clr, s3sa, s3sa::ScriptAssembly, types};
use oh_vfs::{GameInstall, Source, Vfs};

use crate::{rewrite_cache::RewriteCache, ManagedValue, ScriptHost};

const FRAMEWORK: [&str; 3] = ["mscorlib", "System", "System.Xml"];
const REWRITER: &str = "OpenHood.Compat.AssemblyRewriter";
const PINVOKE_REDIRECT: &str = "OpenHood.Compat.PInvokeRedirect";
const REWRITE_STATE: &str = "OpenHood.Compat.RewriteState";
const REPLACEMENTS: &str = "OpenHood.Compat.MethodReplacement";
const MARKED_METHODS: &str = "OpenHood.Compat.MarkedMethods";
const REPLACEMENT_GATE: &str = "OpenHood.Compat.ReplacementGate";
const REPLACEMENT_REPLAY: &str = "OpenHood.Compat.ReplacementReplay";
const REPLACEMENT_BENCH: &str = "OpenHood.Compat.ReplacementBench";

/// Reads winning S3SA images from Game/Bin and an explicitly configured overlay package.
/// Use the same OPENHOOD_SCRIPT_OVERLAY value for native stub generation and boot.
pub fn read_legacy_install(root: &Path, cache: Option<&Path>) -> Result<Vec<ScriptAssembly>> {
    let root = root.canonicalize()?;
    let bin = root.join("Game").join("Bin");
    let install = GameInstall::discover(&root)?;
    let mut sources: Vec<_> = install
        .sources()
        .iter()
        .filter(|source| source.path().parent() == Some(bin.as_path()))
        .cloned()
        .collect();
    ensure!(
        !sources.is_empty(),
        "no package sources in {}",
        bin.display()
    );

    let overlay = std::env::var_os("OPENHOOD_SCRIPT_OVERLAY")
        .filter(|path| !path.is_empty())
        .map(|path| {
            PathBuf::from(path)
                .canonicalize()
                .context("resolve OPENHOOD_SCRIPT_OVERLAY")
        })
        .transpose()?;
    if let Some(path) = &overlay {
        ensure!(path.is_file(), "script overlay must be a package file");
        sources.push(Source::new(path, i32::MAX));
    }
    let vfs = match cache {
        Some(path) => Vfs::with_cache(sources, path)?,
        None => Vfs::new(sources)?,
    };
    let mut images = Vec::new();
    let mut overlay_images = 0;
    for resource in vfs.iter_type(types::S3SA) {
        let key = resource.tgi();
        if vfs.source(&resource).map(|(path, _)| path) == overlay.as_deref() && overlay.is_some() {
            overlay_images += 1;
        }
        let bytes = vfs
            .read(&resource)
            .with_context(|| format!("read S3SA {key}"))?;
        images.push(s3sa::parse(&bytes).with_context(|| format!("decode S3SA {key}"))?);
    }
    ensure!(
        !images.is_empty(),
        "no S3SA resources found in {}",
        bin.display()
    );
    ensure!(
        overlay.is_none() || overlay_images != 0,
        "script overlay contains no S3SA images"
    );
    Ok(images)
}

/// In-memory bootstrap and resolution counts for a group of legacy CLI images.
#[derive(Debug)]
pub struct LegacyLoadReport {
    pub source_images: usize,
    pub framework_replacements: usize,
    pub application_images: usize,
    pub resolved_assembly_references: usize,
    pub resolved_compatibility_references: usize,
    /// Methods rewritten to dispatch to an oh-compat replacement.
    pub replaced_methods: usize,
    /// Time spent rewriting images for method replacements, cache hits included.
    pub replacement_rewrite: Duration,
    /// Where the rewritten images came from.
    pub rewrite_cache: RewriteCacheUse,
}

/// How a load used the local cache of rewritten images.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RewriteCacheUse {
    /// The cache is switched off or does not cover this kind of load.
    Off,
    /// The images of an earlier start were loaded.
    Hit,
    /// The images were rewritten and kept for the next start.
    Stored,
    /// The images were rewritten, and the next start rewrites them again.
    NotStored,
}

/// State of one installed method replacement.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReplacementStatus {
    pub id: String,
    /// `on`, `off`, `shadow` or `record`.
    pub mode: String,
    /// Calls that ran both bodies in shadow or record mode.
    pub observed: u64,
    /// Observed calls whose results differed.
    pub mismatches: u64,
    /// Calls written to the record log.
    pub recorded: u64,
}

/// Assemblies to rewrite for method replacements and attributes to index.
#[derive(Default)]
struct ReplacementPlan {
    assemblies: BTreeSet<String>,
    markers: Vec<(String, String)>,
}

impl ReplacementPlan {
    /// Appends `attribute, assembly, tokens` lines for the image that will be loaded.
    fn index_marked_methods(&self, assembly: &str, image: &[u8], index: &mut String) -> Result<()> {
        for (namespace, name) in &self.markers {
            let tokens = clr::methods_with_attribute(image, namespace, name)
                .with_context(|| format!("list marked methods in {assembly}"))?;
            let tokens: Vec<String> = tokens.iter().map(|token| format!("{token:08x}")).collect();
            index.push_str(&format!(
                "{namespace}.{name}\t{assembly}\t{}\n",
                tokens.join(",")
            ));
        }
        Ok(())
    }
}

struct Image {
    bytes: Vec<u8>,
    metadata: clr::Assembly,
}

impl ScriptHost {
    /// Registers decoded legacy images in dependency order. Use the supplied Mono
    /// framework instead of the old framework images and redirect the supported
    /// legacy reference through the locally built compatibility assembly.
    ///
    /// Call this once on a fresh runtime. An error after registration starts leaves
    /// already loaded images in the Mono domain until process exit.
    pub fn load_legacy_assemblies(
        &mut self,
        source: Vec<ScriptAssembly>,
        cecil: &[u8],
        compatibility: &[u8],
    ) -> Result<LegacyLoadReport> {
        self.load_legacy(source, cecil, compatibility, None)
    }

    /// Registers legacy images with a generated manifest of per-method native export aliases.
    /// Configure the corresponding native library mappings before calling this method.
    pub fn load_legacy_assemblies_with_native_aliases(
        &mut self,
        source: Vec<ScriptAssembly>,
        cecil: &[u8],
        compatibility: &[u8],
        aliases: Vec<u8>,
    ) -> Result<LegacyLoadReport> {
        self.load_legacy(source, cecil, compatibility, Some(aliases))
    }

    /// Sets the method replacement configuration for the next legacy load, replacing the
    /// value read from [`crate::METHOD_REPLACEMENTS_ENV`]. `None` loads images unchanged.
    pub fn set_method_replacements(&mut self, configuration: Option<String>) {
        self.method_replacements = configuration.filter(|config| !config.trim().is_empty());
    }

    /// Changes modes of installed replacements at run time, with the configuration syntax.
    pub fn set_method_replacement_modes(&mut self, configuration: &str) -> Result<()> {
        let result = self.invoke_static(
            REPLACEMENT_GATE,
            "SetModes",
            &[ManagedValue::Bytes(configuration.as_bytes().to_vec())],
        )?;
        ensure!(
            result == ManagedValue::Bool(true),
            "oh-compat rejected replacement modes"
        );
        Ok(())
    }

    /// Reads modes and shadow counters of every installed replacement.
    pub fn method_replacement_status(&mut self) -> Result<Vec<ReplacementStatus>> {
        let text = self.managed_text(REPLACEMENT_GATE, "Report", &[])?;
        text.lines()
            .map(|line| {
                let fields: Vec<&str> = line.split('\t').collect();
                ensure!(fields.len() == 5, "malformed replacement report line");
                Ok(ReplacementStatus {
                    id: fields[0].to_owned(),
                    mode: fields[1].to_owned(),
                    observed: fields[2].parse()?,
                    mismatches: fields[3].parse()?,
                    recorded: fields[4].parse()?,
                })
            })
            .collect()
    }

    /// Returns diagnostic lines: rewrite cache hits and how the last scoring function
    /// search found its methods (`indexed` and `enumerated` assembly counts).
    pub fn method_replacement_diagnostics(&mut self) -> Result<String> {
        self.managed_text(REPLACEMENT_GATE, "Diagnostics", &[])
    }

    /// Replays a record-mode log through the original bodies and the replacements.
    /// Returns tab-separated lines `id, replayed, mismatches, skipped`.
    pub fn replay_method_replacements(&mut self, log: &std::path::Path) -> Result<String> {
        let path = log
            .to_str()
            .context("replacement log path must be valid UTF-8")?;
        self.managed_text(
            REPLACEMENT_REPLAY,
            "Run",
            &[ManagedValue::Bytes(path.as_bytes().to_vec())],
        )
    }

    /// Times original bodies against replacements on the inputs of a record-mode log.
    /// Returns tab-separated lines `id, calls, rounds, original ns/call, replacement ns/call, speedup`.
    pub fn bench_method_replacements(&mut self, log: &std::path::Path) -> Result<String> {
        let path = log
            .to_str()
            .context("replacement log path must be valid UTF-8")?;
        self.managed_text(
            REPLACEMENT_BENCH,
            "Run",
            &[ManagedValue::Bytes(path.as_bytes().to_vec())],
        )
    }

    fn managed_text(
        &mut self,
        type_name: &str,
        method: &str,
        args: &[ManagedValue],
    ) -> Result<String> {
        String::from_utf8(self.managed_bytes(type_name, method, args)?)
            .with_context(|| format!("{type_name}.{method} returned invalid UTF-8"))
    }

    fn managed_bytes(
        &mut self,
        type_name: &str,
        method: &str,
        args: &[ManagedValue],
    ) -> Result<Vec<u8>> {
        let ManagedValue::Bytes(bytes) = self.invoke_static(type_name, method, args)? else {
            anyhow::bail!("{type_name}.{method} must return bytes");
        };
        Ok(bytes)
    }

    fn load_legacy(
        &mut self,
        source: Vec<ScriptAssembly>,
        cecil: &[u8],
        compatibility: &[u8],
        aliases: Option<Vec<u8>>,
    ) -> Result<LegacyLoadReport> {
        let source_images = source.len();
        let mut images = BTreeMap::new();
        for image in source {
            let metadata = clr::inventory(&image.image)
                .with_context(|| format!("read legacy {}", image.metadata.module_name))?;
            let key = metadata.name.clone();
            ensure!(
                images
                    .insert(
                        key.clone(),
                        Image {
                            bytes: image.image,
                            metadata
                        }
                    )
                    .is_none(),
                "duplicate legacy assembly {key}"
            );
        }
        let mut framework_images = Vec::with_capacity(FRAMEWORK.len());
        for framework in FRAMEWORK {
            let image = images
                .remove(framework)
                .with_context(|| format!("missing source framework assembly {framework}"))?;
            framework_images.push(image.bytes);
        }
        let order = dependency_order(&images)?;
        for name in FRAMEWORK {
            let identity = format!(
                "{name}, Version=2.0.0.0, Culture=neutral, PublicKeyToken=b77a5c561934e089"
            );
            self.resolve_reference(&identity)?;
        }
        self.load_assembly_from_memory(cecil)
            .context("load Mono.Cecil")?;
        self.load_assembly_from_memory(compatibility)
            .context("load oh-compat")?;
        // Game code parses tuning numbers with the original runtime's invariant culture.
        ensure!(
            self.invoke_static("OpenHood.Compat.HostCulture", "Apply", &[])?
                == ManagedValue::Bool(true),
            "oh-compat did not apply the invariant culture"
        );

        let redirect_imports = aliases.is_some();
        // Saved task stacks continue unless OPENHOOD_RESTORE_SAVED_TASKS=0 turns them off.
        // The scripts of a new game and of the main menu need the services that
        // come with them.
        let restore_saved_tasks = redirect_imports
            && (std::env::var_os("OPENHOOD_BOOT_SAVE").is_some()
                || ["OPENHOOD_BOOT_WORLD", "OPENHOOD_BOOT_CHAIN"]
                    .iter()
                    .any(|name| std::env::var_os(name).is_some_and(|value| !value.is_empty())))
            && std::env::var("OPENHOOD_RESTORE_SAVED_TASKS").map_or(true, |value| value != "0");
        if restore_saved_tasks {
            ensure!(
                self.invoke_static(REWRITER, "EnableSavedTaskContinuations", &[])?
                    == ManagedValue::Bool(true),
                "oh-compat rejected saved task continuations"
            );
            // The original translator laid out saved frames against the legacy framework bodies.
            for image in framework_images {
                ensure!(
                    self.invoke_static(
                        REWRITER,
                        "RegisterLayoutImage",
                        &[ManagedValue::Bytes(image)]
                    )? == ManagedValue::Bool(true),
                    "oh-compat rejected a legacy framework layout image"
                );
            }
        }
        let plan = match self.method_replacements.clone() {
            Some(configuration) => Some(self.plan_method_replacements(configuration)?),
            None => None,
        };
        let replace_methods = plan.is_some();
        let mut rewrite_cache = RewriteCacheUse::Off;
        let mut keep = None;
        // Replaced methods depend on slots of the running process and have a cache of their own.
        if let Some(aliases) = aliases.as_ref().filter(|_| !replace_methods) {
            if let Some((cache, program)) = RewriteCache::from_env().zip(program_stamp()) {
                let framework = self.managed_bytes(REWRITE_STATE, "Framework", &[])?;
                let mut inputs = vec![
                    program,
                    framework,
                    vec![u8::from(restore_saved_tasks)],
                    cecil.to_vec(),
                    compatibility.to_vec(),
                    aliases.clone(),
                ];
                inputs.extend(order.iter().map(|name| images[name].bytes.clone()));
                if let Some(output) = cache.load(&slices(&inputs)) {
                    if let Some((assemblies, compatibility)) =
                        self.load_rewritten(&images, &order, output)?
                    {
                        return Ok(LegacyLoadReport {
                            source_images,
                            framework_replacements: FRAMEWORK.len(),
                            application_images: order.len(),
                            resolved_assembly_references: assemblies,
                            resolved_compatibility_references: compatibility,
                            replaced_methods: 0,
                            replacement_rewrite: Duration::ZERO,
                            rewrite_cache: RewriteCacheUse::Hit,
                        });
                    }
                }
                rewrite_cache = RewriteCacheUse::NotStored;
                keep = Some((cache, inputs, Vec::with_capacity(order.len())));
            }
        }
        if let Some(aliases) = aliases {
            ensure!(
                self.invoke_static(
                    PINVOKE_REDIRECT,
                    "Configure",
                    &[ManagedValue::Bytes(aliases)]
                )? == ManagedValue::Bool(true),
                "oh-compat rejected the native alias manifest"
            );
        }
        let mut replacement_rewrite = Duration::ZERO;
        let report = self.load_legacy_applications(
            images,
            &order,
            redirect_imports,
            plan.as_ref(),
            &mut replacement_rewrite,
            keep.as_mut().map(|(_, _, rewritten)| rewritten),
        );
        let missing_replacements =
            replace_methods.then(|| self.managed_text(REPLACEMENTS, "Clear", &[]));
        let cleared = self.invoke_static(REWRITER, "ClearDependencies", &[]);
        let aliases_cleared =
            redirect_imports.then(|| self.invoke_static(PINVOKE_REDIRECT, "Clear", &[]));
        let (resolved_assembly_references, resolved_compatibility_references) = report?;
        let replaced_methods = match missing_replacements {
            Some(missing) => {
                let missing = missing?;
                ensure!(
                    missing.is_empty(),
                    "method replacement targets not found: {}",
                    missing.trim_end().replace('\n', ", ")
                );
                self.method_replacement_status()?.len()
            }
            None => 0,
        };
        ensure!(
            cleared? == ManagedValue::Bool(true),
            "oh-compat did not release metadata"
        );
        if let Some(cleared) = aliases_cleared {
            ensure!(
                cleared? == ManagedValue::Bool(true),
                "oh-compat did not release native aliases"
            );
        }
        if let Some((cache, inputs, rewritten)) = keep {
            let state = self.managed_bytes(REWRITE_STATE, "Export", &[])?;
            // An unreadable mod is named at every start, so its images are rewritten at every start.
            if !state.is_empty() {
                let output: Vec<&[u8]> = std::iter::once(&state)
                    .chain(&rewritten)
                    .map(Vec::as_slice)
                    .collect();
                match cache.store(&slices(&inputs), &output) {
                    Ok(()) => rewrite_cache = RewriteCacheUse::Stored,
                    Err(error) => eprintln!("Could not keep the rewritten assemblies: {error}"),
                }
            }
        }
        Ok(LegacyLoadReport {
            source_images,
            framework_replacements: FRAMEWORK.len(),
            application_images: order.len(),
            resolved_assembly_references,
            resolved_compatibility_references,
            replaced_methods,
            replacement_rewrite,
            rewrite_cache,
        })
    }

    /// Loads the output of an earlier rewrite: its state and the images in load order.
    /// Gives nothing, with no image loaded, when oh-compat does not take the state.
    fn load_rewritten(
        &mut self,
        originals: &BTreeMap<String, Image>,
        order: &[String],
        output: Vec<Vec<u8>>,
    ) -> Result<Option<(usize, usize)>> {
        let mut output = output.into_iter();
        let Some(state) = output.next().filter(|_| output.len() == order.len()) else {
            return Ok(None);
        };
        // Saved task stacks are located in the original bodies.
        for image in originals.values() {
            ensure!(
                self.invoke_static(
                    REWRITE_STATE,
                    "RegisterOriginal",
                    &[ManagedValue::Bytes(image.bytes.clone())]
                )? == ManagedValue::Bool(true),
                "oh-compat rejected an original image"
            );
        }
        if self.invoke_static(REWRITE_STATE, "Import", &[ManagedValue::Bytes(state)])?
            != ManagedValue::Bool(true)
        {
            return Ok(None);
        }
        let mut compatibility_count = 0;
        for (name, bytes) in order.iter().zip(output) {
            self.load_assembly_from_memory(&bytes)
                .with_context(|| format!("load rewritten {name}"))?;
            compatibility_count += self.compatibility_count("VerifyRewrite", bytes)?;
        }
        Ok(Some((self.count_dependencies(order)?, compatibility_count)))
    }

    fn count_dependencies(&mut self, order: &[String]) -> Result<usize> {
        let mut count = 0;
        for name in order {
            count += self.compatibility_count("VerifyDependencies", name.as_bytes().to_vec())?;
        }
        Ok(count)
    }

    /// Configures oh-compat and returns the assemblies that declare configured targets and
    /// the attributes whose marked methods the configured replacements want indexed.
    fn plan_method_replacements(&mut self, configuration: String) -> Result<ReplacementPlan> {
        ensure!(
            self.invoke_static(
                REPLACEMENTS,
                "Configure",
                &[ManagedValue::Bytes(configuration.into_bytes())]
            )? == ManagedValue::Bool(true),
            "oh-compat rejected the method replacement configuration"
        );
        let plan = self.managed_text(REPLACEMENTS, "Plan", &[])?;
        let mut result = ReplacementPlan::default();
        for line in plan.lines() {
            let fields: Vec<&str> = line.split('\t').collect();
            match fields.as_slice() {
                ["assembly", name] => {
                    result.assemblies.insert((*name).to_owned());
                }
                ["marker", namespace, name] => {
                    result
                        .markers
                        .push(((*namespace).to_owned(), (*name).to_owned()));
                }
                _ => anyhow::bail!("malformed method replacement plan line"),
            }
        }
        Ok(result)
    }

    fn load_legacy_applications(
        &mut self,
        mut images: BTreeMap<String, Image>,
        order: &[String],
        redirect_imports: bool,
        replacements: Option<&ReplacementPlan>,
        replacement_rewrite: &mut Duration,
        mut rewritten: Option<&mut Vec<Vec<u8>>>,
    ) -> Result<(usize, usize)> {
        // Cecil needs sibling type metadata while writing attributes and other signatures.
        // Those assemblies never leave process memory.
        let needs_rewrite = |image: &Image| needs_rewrite(&image.metadata, redirect_imports);
        if redirect_imports || replacements.is_some() || images.values().any(needs_rewrite) {
            for image in images.values() {
                let registered = self.invoke_static(
                    REWRITER,
                    "RegisterDependency",
                    &[ManagedValue::Bytes(image.bytes.clone())],
                )?;
                ensure!(
                    registered == ManagedValue::Bool(true),
                    "oh-compat rejected sibling metadata"
                );
            }
        }

        let mut compatibility_count = 0;
        let mut marked_index = String::new();
        for name in order {
            let image = images
                .remove(name)
                .context("legacy load plan lost an image")?;
            let rewrite_compatibility = needs_rewrite(&image);
            let mut bytes = if redirect_imports {
                self.rewrite_image(PINVOKE_REDIRECT, image.bytes)?
            } else {
                image.bytes
            };
            if replacements.is_some_and(|plan| plan.assemblies.contains(name)) {
                let started = Instant::now();
                bytes = self.rewrite_image(REPLACEMENTS, bytes)?;
                *replacement_rewrite += started.elapsed();
            }
            let bytes = if rewrite_compatibility {
                self.rewrite_image(REWRITER, bytes)?
            } else {
                bytes
            };
            if let Some(plan) = replacements {
                // Rewriting adds methods and renumbers the MethodDef table, so the index
                // must come from the bytes that are actually loaded.
                plan.index_marked_methods(name, &bytes, &mut marked_index)?;
            }
            self.load_assembly_from_memory(&bytes)
                .with_context(|| format!("load legacy {name}"))?;
            if let Some(rewritten) = &mut rewritten {
                rewritten.push(bytes.clone());
            }
            if rewrite_compatibility {
                compatibility_count += self.compatibility_count("VerifyRewrite", bytes)?;
            }
        }
        if replacements.is_some_and(|plan| !plan.markers.is_empty()) {
            ensure!(
                self.invoke_static(
                    MARKED_METHODS,
                    "Set",
                    &[ManagedValue::Bytes(marked_index.into_bytes())]
                )? == ManagedValue::Bool(true),
                "oh-compat rejected the marked method index"
            );
        }
        Ok((self.count_dependencies(order)?, compatibility_count))
    }

    fn rewrite_image(&mut self, rewriter: &str, bytes: Vec<u8>) -> Result<Vec<u8>> {
        let result = self.invoke_static(rewriter, "Rewrite", &[ManagedValue::Bytes(bytes)])?;
        let ManagedValue::Bytes(rewritten) = result else {
            anyhow::bail!("{rewriter} must return a managed image");
        };
        Ok(rewritten)
    }

    fn compatibility_count(&mut self, method: &str, argument: Vec<u8>) -> Result<usize> {
        let result = self.invoke_static(REWRITER, method, &[ManagedValue::Bytes(argument)])?;
        let ManagedValue::I32(count) = result else {
            anyhow::bail!("oh-compat must return a count from {method}");
        };
        usize::try_from(count).with_context(|| format!("negative oh-compat count from {method}"))
    }
}

fn slices(blocks: &[Vec<u8>]) -> Vec<&[u8]> {
    blocks.iter().map(Vec::as_slice).collect()
}

/// Size and time of the running program. The order of the rewriting steps is compiled into it,
/// so another build must not take the images of this one.
fn program_stamp() -> Option<Vec<u8>> {
    let data = std::env::current_exe().ok()?.metadata().ok()?;
    let modified = data
        .modified()
        .ok()?
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?;
    Some(format!("{} {}", data.len(), modified.as_nanos()).into_bytes())
}

/// Whether the compatibility rewriter must see an application image.
///
/// With the native imports it sees every image and decides itself what to change: any script
/// assembly can hold a frame of a waiting task. A name missing here would lose saved tasks
/// without a message.
fn needs_rewrite(assembly: &clr::Assembly, redirect_imports: bool) -> bool {
    redirect_imports
        || assembly.library_references.iter().any(|reference| {
            reference.assembly == "System" && reference.class == "Sims3.Collections.PriorityQueue"
        })
}

fn dependency_order(images: &BTreeMap<String, Image>) -> Result<Vec<String>> {
    let mut available: BTreeSet<&str> = FRAMEWORK.into_iter().collect();
    for image in images.values() {
        for dependency in &image.metadata.references {
            ensure!(
                images.contains_key(dependency) || available.contains(dependency.as_str()),
                "{} requires missing legacy assembly {dependency}",
                image.metadata.name
            );
        }
    }
    let mut order = Vec::with_capacity(images.len());
    while order.len() < images.len() {
        let next = images.iter().find(|(name, image)| {
            !available.contains(name.as_str())
                && image.metadata.references.iter().all(|dependency| {
                    dependency == *name || available.contains(dependency.as_str())
                })
        });
        let (name, _) = next.context("legacy assembly references contain a cycle")?;
        available.insert(name);
        order.push(name.clone());
    }
    Ok(order)
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn assembly_self_reference_does_not_block_its_load() {
        let images = [(
            "ScriptCore".into(),
            Image {
                bytes: Vec::new(),
                metadata: clr::Assembly {
                    name: "ScriptCore".into(),
                    module: "ScriptCore.dll".into(),
                    references: vec!["ScriptCore".into(), "System".into()],
                    declared_types: Vec::new(),
                    native_methods: Vec::new(),
                    library_references: Vec::new(),
                },
            },
        )]
        .into();
        assert_eq!(dependency_order(&images).unwrap(), ["ScriptCore"]);
    }

    #[test]
    fn every_script_assembly_reaches_the_rewriter() {
        for name in ["Sims3GameplayObjects", "UI", "SomeScriptMod"] {
            let assembly = clr::Assembly {
                name: name.into(),
                module: format!("{name}.dll"),
                references: vec!["SimIFace".into()],
                declared_types: Vec::new(),
                native_methods: Vec::new(),
                library_references: Vec::new(),
            };
            assert!(needs_rewrite(&assembly, true), "{name}");
            assert!(!needs_rewrite(&assembly, false), "{name}");
        }
    }
}
