use std::collections::{BTreeMap, BTreeSet};

use anyhow::{ensure, Context, Result};
use oh_formats::{clr, s3sa::ScriptAssembly};

use crate::aot::{AotCache, AotImage, AotKey, AotPlan};
use crate::{ManagedValue, ScriptHost};

const FRAMEWORK: [&str; 3] = ["mscorlib", "System", "System.Xml"];
const REWRITER: &str = "OpenHood.Compat.AssemblyRewriter";
const PINVOKE_REDIRECT: &str = "OpenHood.Compat.PInvokeRedirect";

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
        let mut plan = AotPlan::default();
        let compatibility_key = match cache {
            Some(cache) => Some(self.load_cached(cache, &mut plan, compatibility.to_vec(), &[])?),
            None => {
                self.load_assembly_from_memory(compatibility)
                    .context("load oh-compat")?;
                None
            }
        };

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
        let aot = cache.map(|cache| (cache, &mut plan, compatibility_key));
        let report = self.load_legacy_applications(images, &order, redirect_imports, aot);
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
            aot: plan,
        })
    }

    fn load_legacy_applications(
        &mut self,
        mut images: BTreeMap<String, Image>,
        order: &[String],
        redirect_imports: bool,
        mut aot: Option<(&AotCache, &mut AotPlan, Option<AotKey>)>,
    ) -> Result<(usize, usize)> {
        // Cecil needs sibling type metadata while writing attributes and other signatures.
        // Those assemblies never leave process memory.
        let needs_rewrite = |image: &Image| {
            image.metadata.library_references.iter().any(|reference| {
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
        let mut keys: BTreeMap<String, AotKey> = BTreeMap::new();
        for name in order {
            let image = images
                .remove(name)
                .context("legacy load plan lost an image")?;
            let rewrite_compatibility = needs_rewrite(&image);
            let references = image.metadata.references.clone();
            let bytes = if redirect_imports {
                self.rewrite_image(PINVOKE_REDIRECT, image.bytes)?
            } else {
                image.bytes
            };
            let bytes = if rewrite_compatibility {
                self.rewrite_image(REWRITER, bytes)?
            } else {
                bytes
            };
            match aot.as_mut() {
                Some((cache, plan, compatibility)) => {
                    // Every rewritten image may reference oh-compat, so its key is
                    // part of every application key.
                    let dependencies = references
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
