use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use anyhow::{ensure, Context, Result};
use oh_formats::{clr, s3sa, s3sa::ScriptAssembly, types};
use oh_vfs::{GameInstall, Source, Vfs};

use crate::{ManagedValue, ScriptHost};

const FRAMEWORK: [&str; 3] = ["mscorlib", "System", "System.Xml"];
const REWRITER: &str = "OpenHood.Compat.AssemblyRewriter";
const PINVOKE_REDIRECT: &str = "OpenHood.Compat.PInvokeRedirect";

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
            && std::env::var_os("OPENHOOD_BOOT_SAVE").is_some()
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
        let report = self.load_legacy_applications(images, &order, redirect_imports);
        let cleared = self.invoke_static(REWRITER, "ClearDependencies", &[]);
        let aliases_cleared =
            redirect_imports.then(|| self.invoke_static(PINVOKE_REDIRECT, "Clear", &[]));
        let (resolved_assembly_references, resolved_compatibility_references) = report?;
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
        })
    }

    fn load_legacy_applications(
        &mut self,
        mut images: BTreeMap<String, Image>,
        order: &[String],
        redirect_imports: bool,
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
        if redirect_imports || images.values().any(needs_rewrite) {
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
            let bytes = if redirect_imports {
                self.rewrite_image(PINVOKE_REDIRECT, image.bytes)?
            } else {
                image.bytes
            };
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
