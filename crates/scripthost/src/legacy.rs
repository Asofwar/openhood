use std::collections::{BTreeMap, BTreeSet};

use anyhow::{ensure, Context, Result};
use oh_formats::{clr, s3sa::ScriptAssembly};

use crate::{ManagedValue, ScriptHost};

const FRAMEWORK: [&str; 3] = ["mscorlib", "System", "System.Xml"];
const REWRITER: &str = "OpenHood.Compat.AssemblyRewriter";
const PINVOKE_REDIRECT: &str = "OpenHood.Compat.PInvokeRedirect";
const REPLACEMENTS: &str = "OpenHood.Compat.MethodReplacement";
const REPLACEMENT_GATE: &str = "OpenHood.Compat.ReplacementGate";
const REPLACEMENT_REPLAY: &str = "OpenHood.Compat.ReplacementReplay";
const REPLACEMENT_BENCH: &str = "OpenHood.Compat.ReplacementBench";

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
        for framework in FRAMEWORK {
            ensure!(
                images.remove(framework).is_some(),
                "missing source framework assembly {framework}"
            );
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
        let replace_methods = match self.method_replacements.clone() {
            Some(configuration) => {
                ensure!(
                    self.invoke_static(
                        REPLACEMENTS,
                        "Configure",
                        &[ManagedValue::Bytes(configuration.into_bytes())]
                    )? == ManagedValue::Bool(true),
                    "oh-compat rejected the method replacement configuration"
                );
                true
            }
            None => false,
        };
        let report =
            self.load_legacy_applications(images, &order, redirect_imports, replace_methods);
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
            replaced_methods,
        })
    }

    fn load_legacy_applications(
        &mut self,
        mut images: BTreeMap<String, Image>,
        order: &[String],
        redirect_imports: bool,
        replace_methods: bool,
    ) -> Result<(usize, usize)> {
        // Cecil needs sibling type metadata while writing attributes and other signatures.
        // Those assemblies never leave process memory.
        let needs_rewrite = |image: &Image| {
            image.metadata.library_references.iter().any(|reference| {
                reference.assembly == "System"
                    && reference.class == "Sims3.Collections.PriorityQueue"
            })
        };
        if redirect_imports || replace_methods || images.values().any(needs_rewrite) {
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
            if replace_methods {
                bytes = self.rewrite_image(REPLACEMENTS, bytes)?;
            }
            if rewrite_compatibility {
                let rewritten = self.rewrite_image(REWRITER, bytes)?;
                self.load_assembly_from_memory(&rewritten)
                    .with_context(|| format!("load rewritten {name}"))?;
                compatibility_count += self.compatibility_count("VerifyRewrite", rewritten)?;
            } else {
                self.load_assembly_from_memory(&bytes)
                    .with_context(|| format!("load legacy {name}"))?;
            }
        }
        let mut dependency_count = 0;
        for name in order {
            dependency_count +=
                self.compatibility_count("VerifyDependencies", name.as_bytes().to_vec())?;
        }
        Ok((dependency_count, compatibility_count))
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
                && image
                    .metadata
                    .references
                    .iter()
                    .all(|name| available.contains(name.as_str()))
        });
        let (name, _) = next.context("legacy assembly references contain a cycle")?;
        available.insert(name);
        order.push(name.clone());
    }
    Ok(order)
}
