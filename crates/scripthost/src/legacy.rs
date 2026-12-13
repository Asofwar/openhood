use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use anyhow::{ensure, Context, Result};
use oh_formats::{clr, s3sa, s3sa::ScriptAssembly, types};
use oh_vfs::{GameInstall, Source, Vfs};

use crate::aot::{AotCache, AotImage, AotKey, AotPlan};
use crate::{ManagedValue, ScriptHost};

const FRAMEWORK: [&str; 3] = ["mscorlib", "System", "System.Xml"];
const REWRITER: &str = "OpenHood.Compat.AssemblyRewriter";
const PINVOKE_REDIRECT: &str = "OpenHood.Compat.PInvokeRedirect";
const REPLACEMENTS: &str = "OpenHood.Compat.MethodReplacement";
const MARKED_METHODS: &str = "OpenHood.Compat.MarkedMethods";
const REPLACEMENT_GATE: &str = "OpenHood.Compat.ReplacementGate";
const REPLACEMENT_REPLAY: &str = "OpenHood.Compat.ReplacementReplay";
const REPLACEMENT_BENCH: &str = "OpenHood.Compat.ReplacementBench";

/// Whether a boot with native aliases rewrites ScriptCore for saved task stacks.
pub fn saved_task_continuations(has_save: bool) -> bool {
    has_save && std::env::var("OPENHOOD_RESTORE_SAVED_TASKS").map_or(true, |value| value != "0")
}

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
    /// Cache keys and states of the images loaded with an AOT cache. Empty without one.
    pub aot: AotPlan,
    /// Methods rewritten to dispatch to an oh-compat replacement.
    pub replaced_methods: usize,
    /// Time spent rewriting images for method replacements, cache hits included.
    pub replacement_rewrite: Duration,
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
        self.load_legacy(source, cecil, compatibility, None, None)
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
        self.load_legacy(source, cecil, compatibility, Some(aliases), None)
    }

    /// Registers legacy images like [`Self::load_legacy_assemblies_with_native_aliases`]
    /// and names `oh-compat` and every application image after its entry in `cache`.
    /// Mono then uses a precompiled module where the entry has one and the JIT
    /// elsewhere. The report's `aot` plan lists images without an entry; pass it to
    /// [`crate::aot::AotCompiler::compile`] to fill the cache for later runs.
    pub fn load_legacy_assemblies_cached(
        &mut self,
        source: Vec<ScriptAssembly>,
        cecil: &[u8],
        compatibility: &[u8],
        aliases: Option<Vec<u8>>,
        cache: &AotCache,
    ) -> Result<LegacyLoadReport> {
        self.load_legacy(source, cecil, compatibility, aliases, Some(cache))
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
        let ManagedValue::Bytes(bytes) = self.invoke_static(type_name, method, args)? else {
            anyhow::bail!("{type_name}.{method} must return UTF-8 bytes");
        };
        String::from_utf8(bytes)
            .with_context(|| format!("{type_name}.{method} returned invalid UTF-8"))
    }

    fn load_legacy(
        &mut self,
        source: Vec<ScriptAssembly>,
        cecil: &[u8],
        compatibility: &[u8],
        aliases: Option<Vec<u8>>,
        cache: Option<&AotCache>,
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
        let mut aot_plan = AotPlan::default();
        let compatibility_key = match cache {
            Some(cache) => {
                Some(self.load_cached(cache, &mut aot_plan, compatibility.to_vec(), &[])?)
            }
            None => {
                self.load_assembly_from_memory(compatibility)
                    .context("load oh-compat")?;
                None
            }
        };
        // Game code parses tuning numbers with the original runtime's invariant culture.
        ensure!(
            self.invoke_static("OpenHood.Compat.HostCulture", "Apply", &[])?
                == ManagedValue::Bool(true),
            "oh-compat did not apply the invariant culture"
        );

        let redirect_imports = aliases.is_some();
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
        // Saved task stacks continue unless OPENHOOD_RESTORE_SAVED_TASKS=0 turns them off.
        let restore_saved_tasks = redirect_imports
            && saved_task_continuations(std::env::var_os("OPENHOOD_BOOT_SAVE").is_some());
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
        let mut replacement_rewrite = Duration::ZERO;
        let report = self.load_legacy_applications(
            images,
            &order,
            redirect_imports,
            plan.as_ref(),
            &mut replacement_rewrite,
            cache.map(|cache| (cache, &mut aot_plan, compatibility_key)),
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
        Ok(LegacyLoadReport {
            source_images,
            framework_replacements: FRAMEWORK.len(),
            application_images: order.len(),
            resolved_assembly_references,
            resolved_compatibility_references,
            aot: aot_plan,
            replaced_methods,
            replacement_rewrite,
        })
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
        mut aot: Option<(&AotCache, &mut AotPlan, Option<AotKey>)>,
    ) -> Result<(usize, usize)> {
        // Cecil needs sibling type metadata while writing attributes and other signatures.
        // Those assemblies never leave process memory.
        let needs_rewrite = |image: &Image| {
            (redirect_imports && image.metadata.name == "ScriptCore")
                || image.metadata.library_references.iter().any(|reference| {
                    reference.assembly == "System"
                        && reference.class == "Sims3.Collections.PriorityQueue"
                })
        };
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
        let mut keys: BTreeMap<String, AotKey> = BTreeMap::new();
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
            match aot.as_mut() {
                Some((cache, plan, compatibility)) => {
                    // Every rewritten image may reference oh-compat, so its key is
                    // part of every application key.
                    let dependencies = image
                        .metadata
                        .references
                        .iter()
                        .filter_map(|reference| keys.get(reference))
                        .chain(compatibility.as_ref())
                        .collect::<Vec<_>>();
                    let key = self
                        .load_cached(cache, plan, bytes.clone(), &dependencies)
                        .with_context(|| format!("load legacy {name}"))?;
                    keys.insert(name.clone(), key);
                }
                None => self
                    .load_assembly_from_memory(&bytes)
                    .with_context(|| format!("load legacy {name}"))?,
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
        let mut dependency_count = 0;
        for name in order {
            dependency_count +=
                self.compatibility_count("VerifyDependencies", name.as_bytes().to_vec())?;
        }
        Ok((dependency_count, compatibility_count))
    }

    fn load_cached(
        &mut self,
        cache: &AotCache,
        plan: &mut AotPlan,
        bytes: Vec<u8>,
        dependencies: &[&AotKey],
    ) -> Result<AotKey> {
        let assembly = clr::inventory(&bytes)
            .context("read CLI assembly metadata")?
            .name;
        let key = cache.key(&bytes, dependencies);
        self.load_assembly_from_memory_named(&bytes, &cache.image_name(&key, &assembly))?;
        let cached = cache.lookup(&key, &assembly);
        plan.images
            .push(AotImage::new(assembly, key.clone(), cached, bytes));
        Ok(key)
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
}
