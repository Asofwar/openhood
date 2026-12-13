//! Local ahead-of-time compilation cache for managed images.
//!
//! Images that the host loads from memory are named after a path inside the cache:
//! `<root>/<key>/<assembly>.dll`. Mono looks for a precompiled module next to that
//! name (`<assembly>.dll` plus the platform's shared library suffix) when the
//! assembly is registered, so a populated cache entry replaces JIT compilation for
//! the methods it covers and every other method stays on the JIT.
//!
//! The cache only ever exists on the user's computer. It holds native code compiled
//! from the user's own copy of the game, so it must never be committed, packaged or
//! transmitted. Compiler inputs are written to a private staging directory under the
//! cache root and removed when compilation finishes.

use std::ffi::OsString;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{mpsc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{bail, ensure, Context, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// Bumped when the cache layout or the compiler command changes incompatibly.
pub const CACHE_FORMAT: u32 = 1;

/// Suffix Mono appends to an image name when it looks for a precompiled module.
pub const MODULE_SUFFIX: &str = if cfg!(windows) {
    ".dll"
} else if cfg!(target_os = "macos") {
    ".dylib"
} else {
    ".so"
};

const MANIFEST: &str = "manifest.json";
const COMPILE_LOG: &str = "compile.log";
const JIT_METHODS: &str = "jit-methods.txt";
const STAGING_PREFIX: &str = ".staging-";
const COMPLETE_PREFIX: &str = "complete-";

/// Directories to prepend to `PATH` and extra variables for the compiler process.
type NativeTools = (Vec<PathBuf>, Vec<(OsString, OsString)>);

/// Code generator used for cached modules.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Backend {
    /// Mono's own code generator. Available with every Mono build.
    Mono,
    /// LLVM through Mono's `opt` and `llc`. Needs a compiler built with LLVM.
    Llvm,
}

impl Backend {
    fn as_str(self) -> &'static str {
        match self {
            Self::Mono => "mono",
            Self::Llvm => "llvm",
        }
    }
}

/// Content key of one cache entry, as lowercase hex.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct AotKey(String);

impl AotKey {
    /// Returns the key's directory name.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for AotKey {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.0)
    }
}

/// Identity of everything outside the image that changes generated code.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuntimeIdentity {
    digest: String,
    backend: Backend,
}

impl RuntimeIdentity {
    /// Hashes the runtime library and the selected backend.
    ///
    /// `runtime_library` is the Mono DLL the host loads. Its bytes change with every
    /// Mono build, which also changes the AOT file format and trampolines.
    pub fn from_runtime_library(runtime_library: &Path, backend: Backend) -> Result<Self> {
        let bytes = fs::read(runtime_library)
            .with_context(|| format!("read Mono runtime {}", runtime_library.display()))?;
        Ok(Self::from_parts(&bytes, backend))
    }

    /// Builds an identity from raw runtime bytes. Used by tests and tools.
    pub fn from_parts(runtime: &[u8], backend: Backend) -> Self {
        let mut hasher = Sha256::new();
        hasher.update(b"openhood-aot-runtime\0");
        hasher.update(CACHE_FORMAT.to_le_bytes());
        hasher.update(backend.as_str().as_bytes());
        hasher.update([0]);
        hasher.update(runtime);
        Self {
            digest: hex(&hasher.finalize()),
            backend,
        }
    }

    /// Returns the backend that new cache entries use.
    pub fn backend(&self) -> Backend {
        self.backend
    }
}

/// A cache root plus the runtime identity that its keys depend on.
#[derive(Debug, Clone)]
pub struct AotCache {
    root: PathBuf,
    runtime: RuntimeIdentity,
}

impl AotCache {
    /// Default root: `%LOCALAPPDATA%\openhood\aot` on Windows, the platform's local
    /// data directory elsewhere.
    pub fn default_root() -> Option<PathBuf> {
        dirs::data_local_dir().map(|root| root.join("openhood").join("aot"))
    }

    /// Opens or creates a cache root.
    pub fn open(root: impl Into<PathBuf>, runtime: RuntimeIdentity) -> Result<Self> {
        let root = root.into();
        fs::create_dir_all(&root)
            .with_context(|| format!("create AOT cache {}", root.display()))?;
        let root = fs::canonicalize(&root).context("locate the AOT cache")?;
        Ok(Self {
            root: strip_verbatim(root),
            runtime,
        })
    }

    /// Returns the cache root.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Returns the runtime identity used for keys.
    pub fn runtime(&self) -> &RuntimeIdentity {
        &self.runtime
    }

    /// Computes the key of an image from its exact bytes and the keys of the
    /// cached images it references. Mono rejects a module whose dependencies changed,
    /// so a dependency's key is part of its dependents' keys.
    pub fn key(&self, image: &[u8], dependencies: &[&AotKey]) -> AotKey {
        let mut dependencies = dependencies.to_vec();
        dependencies.sort();
        dependencies.dedup();
        let mut hasher = Sha256::new();
        hasher.update(b"openhood-aot-image\0");
        hasher.update(self.runtime.digest.as_bytes());
        hasher.update((image.len() as u64).to_le_bytes());
        hasher.update(image);
        for dependency in dependencies {
            hasher.update([0]);
            hasher.update(dependency.0.as_bytes());
        }
        // 128 bits keep directory names short enough for long Windows profile paths.
        AotKey(hex(&hasher.finalize()[..16]))
    }

    /// Path given to Mono as the in-memory image's file name.
    pub fn image_name(&self, key: &AotKey, assembly: &str) -> PathBuf {
        self.root.join(key.as_str()).join(format!("{assembly}.dll"))
    }

    /// Path where Mono looks for the module of an image named by [`Self::image_name`].
    pub fn module_path(&self, key: &AotKey, assembly: &str) -> PathBuf {
        self.root
            .join(key.as_str())
            .join(format!("{assembly}.dll{MODULE_SUFFIX}"))
    }

    /// Returns the manifest of a complete entry: compiled by this cache format and
    /// with its module present.
    pub fn lookup(&self, key: &AotKey, assembly: &str) -> Option<Manifest> {
        let manifest = self.root.join(key.as_str()).join(MANIFEST);
        let manifest: Manifest = serde_json::from_slice(&fs::read(manifest).ok()?).ok()?;
        (manifest.format == CACHE_FORMAT
            && manifest.assembly == assembly
            && self.module_path(key, assembly).is_file())
        .then_some(manifest)
    }

    /// Hashes caller-defined inputs, such as package file sizes and times and the
    /// compatibility files, together with the runtime identity. Used with
    /// [`Self::mark_complete`] to skip loading Mono when nothing changed.
    pub fn input_fingerprint<'a>(&self, parts: impl IntoIterator<Item = &'a [u8]>) -> String {
        let mut hasher = Sha256::new();
        hasher.update(b"openhood-aot-inputs\0");
        hasher.update(self.runtime.digest.as_bytes());
        for part in parts {
            hasher.update((part.len() as u64).to_le_bytes());
            hasher.update(part);
        }
        hex(&hasher.finalize()[..16])
    }

    /// Records that every image of `plan` has an entry for the inputs identified by
    /// `fingerprint`. Replaces markers of other inputs.
    pub fn mark_complete(&self, fingerprint: &str, plan: &AotPlan) -> Result<()> {
        ensure!(
            plan.is_complete(),
            "the AOT plan has images without entries"
        );
        let mut text = String::new();
        for image in &plan.images {
            text.push_str(&format!("{}\t{}\n", image.key, image.assembly));
        }
        let name = format!("{COMPLETE_PREFIX}{fingerprint}.txt");
        if let Ok(entries) = fs::read_dir(&self.root) {
            for entry in entries.flatten() {
                let file = entry.file_name();
                let file = file.to_string_lossy();
                if file.starts_with(COMPLETE_PREFIX) && file != name {
                    let _ = fs::remove_file(entry.path());
                }
            }
        }
        fs::write(self.root.join(name), text).context("write AOT completion marker")
    }

    /// Returns true when a marker for `fingerprint` exists and all of its entries
    /// are still complete.
    pub fn is_marked_complete(&self, fingerprint: &str) -> bool {
        let marker = self
            .root
            .join(format!("{COMPLETE_PREFIX}{fingerprint}.txt"));
        let Ok(text) = fs::read_to_string(marker) else {
            return false;
        };
        let mut lines = text.lines().peekable();
        lines.peek().is_some()
            && lines.all(|line| {
                line.split_once('\t').is_some_and(|(key, assembly)| {
                    self.lookup(&AotKey(key.to_owned()), assembly).is_some()
                })
            })
    }

    /// Removes other entries of the same assembly after a new one was written.
    fn remove_superseded(&self, keep: &AotKey, assembly: &str) {
        let Ok(entries) = fs::read_dir(&self.root) else {
            return;
        };
        for entry in entries.flatten() {
            let name = entry.file_name();
            if name.to_string_lossy() == keep.as_str() {
                continue;
            }
            let manifest = entry.path().join(MANIFEST);
            let Ok(bytes) = fs::read(&manifest) else {
                continue;
            };
            let Ok(old) = serde_json::from_slice::<Manifest>(&bytes) else {
                continue;
            };
            if old.assembly == assembly {
                let _ = fs::remove_dir_all(entry.path());
            }
        }
    }
}

/// One image registered with the host while a cache was active.
#[derive(Clone)]
pub struct AotImage {
    /// Assembly simple name.
    pub assembly: String,
    /// Cache key.
    pub key: AotKey,
    /// Manifest when a usable entry already existed before loading.
    pub cached: Option<Manifest>,
    bytes: Vec<u8>,
}

impl std::fmt::Debug for AotImage {
    /// Omits the image bytes: they are the user's game code.
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("AotImage")
            .field("assembly", &self.assembly)
            .field("key", &self.key)
            .field("cached", &self.cached.is_some())
            .field("bytes", &self.bytes.len())
            .finish()
    }
}

impl AotImage {
    pub(crate) fn new(
        assembly: String,
        key: AotKey,
        cached: Option<Manifest>,
        bytes: Vec<u8>,
    ) -> Self {
        Self {
            assembly,
            key,
            cached,
            bytes,
        }
    }
}

/// Images loaded with cache names, in load order.
#[derive(Debug, Clone, Default)]
pub struct AotPlan {
    pub images: Vec<AotImage>,
}

impl AotPlan {
    /// Images without a usable cache entry.
    pub fn pending(&self) -> impl Iterator<Item = &AotImage> {
        self.images.iter().filter(|image| image.cached.is_none())
    }

    /// Returns true when every image has a cache entry.
    pub fn is_complete(&self) -> bool {
        self.pending().next().is_none()
    }

    /// Drops the image bytes kept for compilation.
    pub fn release_images(&mut self) {
        for image in &mut self.images {
            image.bytes = Vec::new();
        }
    }
}

/// Summary of one compiled entry, stored as `manifest.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Manifest {
    pub format: u32,
    pub assembly: String,
    pub backend: Backend,
    pub stats: CompileStats,
    /// Compilation time in milliseconds.
    pub compile_ms: u64,
}

/// Method counts reported by the Mono AOT compiler.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompileStats {
    /// Methods the compiler considered.
    pub methods: u32,
    /// Methods with precompiled code.
    pub compiled: u32,
    /// Methods compiled by LLVM, when the backend was LLVM.
    pub llvm: Option<u32>,
    /// Methods the compiler reported as skipped or failed. They run on the JIT.
    pub jit_methods: Vec<String>,
}

/// Parses the stdout and stderr of `mono --aot=stats,print-skipped`.
///
/// Recognizes the `Compiled: N/M` summary, `Skip (<reason>): <method>` lines and
/// `Unable to compile method '<method>' due to: '<reason>'` errors. Unknown lines
/// are ignored.
pub fn parse_compiler_output(output: &str) -> CompileStats {
    let mut stats = CompileStats::default();
    for line in output.lines().map(str::trim) {
        if let Some(rest) = line.strip_prefix("Compiled: ") {
            let (counts, tail) = rest.split_once(' ').unwrap_or((rest, ""));
            if let Some((compiled, methods)) = counts.split_once('/') {
                stats.compiled = compiled.parse().unwrap_or(0);
                stats.methods = methods.trim_end_matches(',').parse().unwrap_or(0);
            }
            if let Some(llvm) = tail.split_once("LLVM: ").map(|(_, value)| value) {
                stats.llvm = llvm
                    .split(|character: char| !character.is_ascii_digit())
                    .next()
                    .and_then(|count| count.parse().ok());
            }
        } else if let Some(rest) = line.strip_prefix("Skip (") {
            if let Some((reason, method)) = rest.split_once("): ") {
                stats.jit_methods.push(format!("{method}\t{reason}"));
            }
        } else if let Some(at) = line.find("Unable to compile method '") {
            let rest = &line[at + "Unable to compile method '".len()..];
            if let Some((method, reason)) = rest.split_once("' due to: ") {
                let reason = reason.trim_end_matches('.').trim_matches('\'');
                stats.jit_methods.push(format!("{method}\t{reason}"));
            }
        }
    }
    stats
}

/// Progress events while compiling a plan.
#[derive(Debug, Clone)]
pub enum Progress {
    /// Compilation of an image started.
    Started {
        assembly: String,
        index: usize,
        total: usize,
    },
    /// An image finished and its entry was written.
    Finished {
        assembly: String,
        stats: CompileStats,
        elapsed: Duration,
    },
    /// An image failed. Its methods keep running on the JIT.
    Failed {
        assembly: String,
        error: String,
        log: PathBuf,
    },
}

/// Result of compiling a plan.
#[derive(Debug, Default)]
pub struct CompileSummary {
    pub compiled: Vec<String>,
    pub failed: Vec<String>,
    pub elapsed: Duration,
}

/// The Mono AOT compiler and the native tools it calls.
#[derive(Debug, Clone)]
pub struct AotCompiler {
    mono: PathBuf,
    path: Vec<PathBuf>,
    env: Vec<(OsString, OsString)>,
    llvm_path: Option<PathBuf>,
    jobs: usize,
}

impl AotCompiler {
    /// Creates a compiler from explicit parts.
    ///
    /// `path` is prepended to `PATH` of the compiler process and `env` is added to
    /// its environment. `llvm_path` is the directory with Mono's `opt` and `llc`.
    pub fn new(
        mono: PathBuf,
        path: Vec<PathBuf>,
        env: Vec<(OsString, OsString)>,
        llvm_path: Option<PathBuf>,
    ) -> Self {
        let jobs = std::thread::available_parallelism()
            .map(|count| (count.get() / 2).clamp(1, 4))
            .unwrap_or(1);
        Self {
            mono,
            path,
            env,
            llvm_path,
            jobs,
        }
    }

    /// Finds the compiler of a Mono installation and the native tools it needs.
    ///
    /// Overrides: `OPENHOOD_AOT_COMPILER` (a `mono` executable, for example a build
    /// with LLVM), `OPENHOOD_AOT_LLVM_PATH` (directory with Mono's `opt` and `llc`),
    /// `OPENHOOD_AOT_CLANG` (Windows: `clang.exe`, which Mono uses as its assembler).
    /// On Windows the MSVC linker and its library paths come from the installed
    /// Visual Studio or Build Tools.
    pub fn discover(mono_root: &Path) -> Result<Self> {
        let mono = env_path("OPENHOOD_AOT_COMPILER").unwrap_or_else(|| {
            mono_root
                .join("bin")
                .join(if cfg!(windows) { "mono.exe" } else { "mono" })
        });
        ensure!(
            mono.is_file(),
            "Mono AOT compiler not found at {}",
            mono.display()
        );
        let llvm_path = env_path("OPENHOOD_AOT_LLVM_PATH");
        let (path, env) = native_tools()?;
        Ok(Self::new(mono, path, env, llvm_path))
    }

    /// Backend that this compiler produces.
    pub fn backend(&self) -> Backend {
        if self.llvm_path.is_some() {
            Backend::Llvm
        } else {
            Backend::Mono
        }
    }

    /// Limits the number of compiler processes that run at once.
    pub fn with_jobs(mut self, jobs: usize) -> Self {
        self.jobs = jobs.max(1);
        self
    }

    /// Reads `mono --version` and reports whether it was built with LLVM.
    pub fn llvm_supported(&self) -> Result<bool> {
        let output = Command::new(&self.mono)
            .arg("--version")
            .output()
            .with_context(|| format!("run {}", self.mono.display()))?;
        let text = String::from_utf8_lossy(&output.stdout);
        Ok(runtime_has_llvm(&text))
    }

    /// Compiles every pending image of a plan into the cache.
    ///
    /// All images of the plan are written to a staging directory first because the
    /// compiler resolves references from files. The staging directory is removed
    /// afterwards, also on failure. A failed image leaves no entry, so the next run
    /// tries again; its methods run on the JIT meanwhile.
    pub fn compile(
        &self,
        cache: &AotCache,
        plan: &AotPlan,
        mut progress: impl FnMut(Progress),
    ) -> Result<CompileSummary> {
        let started = Instant::now();
        let pending = plan.pending().collect::<Vec<_>>();
        let mut summary = CompileSummary::default();
        if pending.is_empty() {
            return Ok(summary);
        }
        ensure!(
            plan.images.iter().all(|image| !image.bytes.is_empty()),
            "AOT plan images were already released"
        );
        if cache.runtime.backend == Backend::Llvm {
            ensure!(
                self.backend() == Backend::Llvm,
                "the cache expects LLVM modules: set OPENHOOD_AOT_LLVM_PATH"
            );
            ensure!(
                self.llvm_supported()?,
                "{} was built without LLVM",
                self.mono.display()
            );
        }
        let staging = Staging::create(cache.root())?;
        for image in &plan.images {
            let path = staging.path.join(format!("{}.dll", image.assembly));
            fs::write(&path, &image.bytes).with_context(|| format!("stage {}", path.display()))?;
        }

        let total = pending.len();
        let queue = Mutex::new(pending.into_iter().enumerate());
        let (events, received) = mpsc::channel();
        std::thread::scope(|scope| {
            for _ in 0..self.jobs.min(total) {
                let events = events.clone();
                let queue = &queue;
                let staging = &staging.path;
                scope.spawn(move || loop {
                    let next = queue.lock().ok().and_then(|mut queue| queue.next());
                    let Some((index, image)) = next else {
                        break;
                    };
                    let _ = events.send(Progress::Started {
                        assembly: image.assembly.clone(),
                        index,
                        total,
                    });
                    let started = Instant::now();
                    let log = cache.root.join(image.key.as_str()).join(COMPILE_LOG);
                    let event = match self.compile_one(cache, staging, image) {
                        Ok(stats) => Progress::Finished {
                            assembly: image.assembly.clone(),
                            stats,
                            elapsed: started.elapsed(),
                        },
                        Err(error) => Progress::Failed {
                            assembly: image.assembly.clone(),
                            error: format!("{error:#}"),
                            log,
                        },
                    };
                    let _ = events.send(event);
                });
            }
            drop(events);
            for event in received {
                match &event {
                    Progress::Finished { assembly, .. } => summary.compiled.push(assembly.clone()),
                    Progress::Failed { assembly, .. } => summary.failed.push(assembly.clone()),
                    Progress::Started { .. } => {}
                }
                progress(event);
            }
        });
        summary.elapsed = started.elapsed();
        Ok(summary)
    }

    fn compile_one(
        &self,
        cache: &AotCache,
        staging: &Path,
        image: &AotImage,
    ) -> Result<CompileStats> {
        let entry = cache.root.join(image.key.as_str());
        if entry.exists() {
            fs::remove_dir_all(&entry)
                .with_context(|| format!("clear incomplete entry {}", entry.display()))?;
        }
        fs::create_dir_all(&entry).with_context(|| format!("create {}", entry.display()))?;
        let module = cache.module_path(&image.key, &image.assembly);
        let temp = staging.join(format!("tmp-{}", image.assembly));
        fs::create_dir_all(&temp)?;
        let mut options = vec![
            format!("outfile={}", module.display()),
            format!("temp-path={}", temp.display()),
            "nodebug".to_owned(),
            "stats".to_owned(),
            "print-skipped".to_owned(),
        ];
        if let Some(llvm) = &self.llvm_path {
            options.push("llvm".to_owned());
            // Mono concatenates this prefix with the tool name.
            let mut prefix = llvm.as_os_str().to_owned();
            prefix.push(std::path::MAIN_SEPARATOR_STR);
            options.push(format!("llvm-path={}", Path::new(&prefix).display()));
        }

        let mut command = Command::new(&self.mono);
        command
            .arg(format!("--aot={}", options.join(",")))
            .arg(staging.join(format!("{}.dll", image.assembly)))
            .current_dir(staging)
            .env("MONO_PATH", staging)
            .envs(self.env.iter().map(|(key, value)| (key, value)));
        if !self.path.is_empty() {
            let inherited = std::env::var_os("PATH").unwrap_or_default();
            let path = std::env::join_paths(
                self.path
                    .iter()
                    .cloned()
                    .chain(std::env::split_paths(&inherited)),
            )
            .context("join compiler PATH")?;
            command.env("PATH", path);
        }
        let started = Instant::now();
        let output = command
            .output()
            .with_context(|| format!("run {}", self.mono.display()))?;
        let elapsed = started.elapsed();
        let mut log = output.stdout.clone();
        log.extend_from_slice(&output.stderr);
        fs::write(entry.join(COMPILE_LOG), &log)?;
        let text = String::from_utf8_lossy(&log);
        if !output.status.success() || !module.is_file() {
            let _ = fs::remove_file(&module);
            bail!(
                "mono --aot exited with {} for {}",
                output.status,
                image.assembly
            );
        }
        let stats = parse_compiler_output(&text);
        let mut methods = io::BufWriter::new(fs::File::create(entry.join(JIT_METHODS))?);
        for method in &stats.jit_methods {
            writeln!(methods, "{method}")?;
        }
        methods.flush()?;
        let manifest = Manifest {
            format: CACHE_FORMAT,
            assembly: image.assembly.clone(),
            backend: self.backend(),
            stats: stats.clone(),
            compile_ms: u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX),
        };
        // The manifest is written last: its presence marks a complete entry.
        fs::write(entry.join(MANIFEST), serde_json::to_vec_pretty(&manifest)?)?;
        cache.remove_superseded(&image.key, &image.assembly);
        Ok(stats)
    }
}

/// Returns true when `mono --version` output reports an LLVM-enabled build.
pub fn runtime_has_llvm(version: &str) -> bool {
    version.lines().any(|line| {
        let line = line.trim();
        line.strip_prefix("LLVM:")
            .is_some_and(|value| value.trim_start().starts_with("yes"))
    })
}

/// Classifies Mono AOT log messages captured by the host.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AotLoadLog {
    /// Modules Mono loaded, by module path.
    pub loaded: Vec<String>,
    /// Modules Mono rejected, with its reason.
    pub rejected: Vec<String>,
}

impl AotLoadLog {
    /// Builds the summary from raw `aot` trace messages.
    pub fn from_messages<'a>(messages: impl IntoIterator<Item = &'a str>) -> Self {
        let mut log = Self::default();
        for message in messages {
            if let Some(found) = message
                .strip_prefix("AOT: image '")
                .and_then(|rest| rest.strip_suffix("' found."))
            {
                log.loaded.push(found.to_owned());
            } else if message.starts_with("AOT: module ") && message.contains("unusable") {
                log.rejected.push(message.to_owned());
            }
        }
        log
    }

    /// Counts modules of `plan` that Mono loaded.
    pub fn loaded_from(&self, cache: &AotCache, plan: &AotPlan) -> usize {
        let loaded = self
            .loaded
            .iter()
            .map(|path| normalize(path))
            .collect::<std::collections::BTreeSet<_>>();
        plan.images
            .iter()
            .filter(|image| {
                loaded.contains(&normalize(
                    &cache
                        .module_path(&image.key, &image.assembly)
                        .to_string_lossy(),
                ))
            })
            .count()
    }
}

fn normalize(path: &str) -> String {
    path.replace('\\', "/").to_ascii_lowercase()
}

struct Staging {
    path: PathBuf,
}

impl Staging {
    fn create(root: &Path) -> Result<Self> {
        // Leftovers of an interrupted compilation contain extracted images.
        if let Ok(entries) = fs::read_dir(root) {
            for entry in entries.flatten() {
                if entry
                    .file_name()
                    .to_string_lossy()
                    .starts_with(STAGING_PREFIX)
                {
                    let _ = fs::remove_dir_all(entry.path());
                }
            }
        }
        let path = root.join(format!("{STAGING_PREFIX}{}", std::process::id()));
        fs::create_dir_all(&path).with_context(|| format!("create {}", path.display()))?;
        Ok(Self { path })
    }
}

impl Drop for Staging {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn env_path(name: &str) -> Option<PathBuf> {
    std::env::var_os(name)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
}

fn hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut text = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        text.push(DIGITS[usize::from(byte >> 4)] as char);
        text.push(DIGITS[usize::from(byte & 15)] as char);
    }
    text
}

/// Removes the `\\?\` prefix that `canonicalize` adds on Windows. Mono builds
/// module names by appending to the image name and passes them to `LoadLibrary`.
fn strip_verbatim(path: PathBuf) -> PathBuf {
    let text = path.to_string_lossy();
    if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
        PathBuf::from(format!(r"\\{rest}"))
    } else if let Some(rest) = text.strip_prefix(r"\\?\") {
        PathBuf::from(rest)
    } else {
        path
    }
}

/// Native assembler and linker for the Windows MSVC build of Mono: Mono runs
/// `clang.exe` as its assembler and `link.exe` as its linker.
#[cfg(windows)]
fn native_tools() -> Result<NativeTools> {
    let linker = cc::windows_registry::find_tool("x86_64-pc-windows-msvc", "link.exe").context(
        "MSVC link.exe not found: install Visual Studio Build Tools with the C++ x64 tools",
    )?;
    let mut path = Vec::new();
    let mut env = Vec::new();
    for (key, value) in linker.get_envs() {
        if key.eq_ignore_ascii_case("PATH") {
            path.extend(std::env::split_paths(value));
        } else {
            env.push((key.to_owned(), value.to_owned()));
        }
    }
    if let Some(directory) = linker.path().parent() {
        path.insert(0, directory.to_owned());
    }
    let clang = env_path("OPENHOOD_AOT_CLANG")
        .or_else(|| visual_studio_clang(linker.path()))
        .or_else(|| {
            let program_files = std::env::var_os("ProgramFiles")?;
            let clang = Path::new(&program_files).join("LLVM/bin/clang.exe");
            clang.is_file().then_some(clang)
        })
        .or_else(|| {
            let inherited = std::env::var_os("PATH")?;
            std::env::split_paths(&inherited)
                .map(|directory| directory.join("clang.exe"))
                .find(|clang| clang.is_file())
        })
        .context(
            "clang.exe not found: install the Visual Studio component \"C++ Clang tools for Windows\" or LLVM, or set OPENHOOD_AOT_CLANG",
        )?;
    if let Some(directory) = clang.parent() {
        path.insert(0, directory.to_owned());
    }
    Ok((path, env))
}

/// `<VS>\VC\Tools\MSVC\<version>\bin\Hostx64\x64\link.exe` has its sibling Clang in
/// `<VS>\VC\Tools\Llvm\x64\bin\clang.exe`.
#[cfg(windows)]
fn visual_studio_clang(linker: &Path) -> Option<PathBuf> {
    let tools = linker.ancestors().nth(6)?;
    let clang = tools.join("Llvm").join("x64").join("bin").join("clang.exe");
    clang.is_file().then_some(clang)
}

#[cfg(not(windows))]
fn native_tools() -> Result<NativeTools> {
    Ok((Vec::new(), Vec::new()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cache(root: &Path) -> AotCache {
        AotCache::open(root, RuntimeIdentity::from_parts(b"runtime", Backend::Mono)).unwrap()
    }

    /// Exercise the real rewriter and Mono loader without game packages or an AOT compiler.
    #[test]
    #[ignore = "requires Mono with mcs, Cecil and the locally built oh-compat"]
    fn profiled_host_keys_the_final_redirected_image() -> Result<()> {
        use oh_formats::{clr, s3sa};

        let mono = env_path("OPENHOOD_MONO_DIR").context("set OPENHOOD_MONO_DIR")?;
        let cecil = fs::read(env_path("OPENHOOD_MONO_CECIL").context("set OPENHOOD_MONO_CECIL")?)?;
        let compat =
            fs::read(env_path("OPENHOOD_MONO_COMPAT").context("set OPENHOOD_MONO_COMPAT")?)?;
        let framework = mono.join("lib/mono/4.5");
        let temp = tempfile::tempdir()?;
        let directory = temp.path();
        fs::write(
            directory.join("Fixture.cs"),
            r#"public static class Fixture {
                [System.Runtime.InteropServices.DllImport("Sims3Common")]
                private static extern int FixtureImport();
                public static int Answer() { return 42; }
            }"#,
        )?;
        let status = Command::new(mono.join("bin/mono"))
            .arg(framework.join("mcs.exe"))
            .args(["-target:library", "Fixture.cs"])
            .current_dir(directory)
            .status()?;
        ensure!(status.success(), "failed to compile synthetic fixture");
        let mut source = Vec::new();
        for (root, name) in [
            (framework.as_path(), "mscorlib.dll"),
            (&framework, "System.dll"),
            (&framework, "System.Xml.dll"),
            (directory, "Fixture.dll"),
        ] {
            source.push(s3sa::ScriptAssembly {
                version: 1,
                game_version: None,
                reserved: 0,
                checksum: [0; 64],
                blocks: vec![],
                image: fs::read(root.join(name))?,
                metadata: s3sa::Metadata {
                    module_name: name.into(),
                    version: "v4.0.30319".into(),
                },
            });
        }
        let original = &source.last().unwrap().image;
        let token = clr::inventory(original)?.native_methods[0].metadata_token;
        let aliases = format!("Fixture\t{token}\tFixtureAlias\t\tSims3Common\tFixtureImport\n");
        let cache = cache(&directory.join("cache"));
        let bridge_key = cache.key(&compat, &[]);
        let original_key = cache.key(original, &[&bridge_key]);
        let mut host = crate::ScriptHost::new_profiled()?;
        host.set_method_replacements(None);
        let report = host.load_legacy_assemblies_cached(
            source,
            &cecil,
            &compat,
            Some(aliases.into_bytes()),
            &cache,
        )?;
        let [bridge, fixture] = report.aot.images.as_slice() else {
            bail!("unexpected loaded images: {:?}", report.aot);
        };
        assert_eq!(bridge.key, bridge_key);
        assert_ne!(fixture.key, original_key);
        assert_eq!(fixture.key, cache.key(&fixture.bytes, &[&bridge.key]));
        let redirected = clr::inventory(&fixture.bytes)?;
        assert_eq!(
            redirected.native_methods[0].entry_point.as_deref(),
            Some("FixtureAlias")
        );
        assert_eq!(
            host.invoke_static("Fixture", "Answer", &[])?,
            crate::ManagedValue::I32(42)
        );
        Ok(())
    }

    #[test]
    fn keys_depend_on_bytes_dependencies_and_runtime() {
        let directory = tempfile::tempdir().unwrap();
        let cache = cache(directory.path());
        let base = cache.key(b"core", &[]);
        let app = cache.key(b"app", &[&base]);
        assert_eq!(app, cache.key(b"app", &[&base, &base]));
        assert_ne!(app, cache.key(b"app", &[]));
        assert_ne!(app, cache.key(b"app", &[&cache.key(b"core2", &[])]));
        assert_ne!(app, cache.key(b"app2", &[&base]));
        assert_eq!(app.as_str().len(), 32);

        let other = AotCache::open(
            directory.path(),
            RuntimeIdentity::from_parts(b"runtime 2", Backend::Mono),
        )
        .unwrap();
        assert_ne!(app, other.key(b"app", &[&base]));
        let llvm = AotCache::open(
            directory.path(),
            RuntimeIdentity::from_parts(b"runtime", Backend::Llvm),
        )
        .unwrap();
        assert_ne!(app, llvm.key(b"app", &[&base]));
    }

    #[test]
    fn module_sits_next_to_the_image_name() {
        let directory = tempfile::tempdir().unwrap();
        let cache = cache(directory.path());
        let key = cache.key(b"x", &[]);
        let name = cache.image_name(&key, "ScriptCore");
        let module = cache.module_path(&key, "ScriptCore");
        assert_eq!(
            module.to_string_lossy(),
            format!("{}{MODULE_SUFFIX}", name.to_string_lossy())
        );
        assert!(name.starts_with(cache.root()));
    }

    #[test]
    fn lookup_needs_manifest_and_module() {
        let directory = tempfile::tempdir().unwrap();
        let cache = cache(directory.path());
        let key = cache.key(b"x", &[]);
        assert!(cache.lookup(&key, "A").is_none());
        let entry = cache.root().join(key.as_str());
        fs::create_dir_all(&entry).unwrap();
        let manifest = Manifest {
            format: CACHE_FORMAT,
            assembly: "A".to_owned(),
            backend: Backend::Mono,
            stats: CompileStats::default(),
            compile_ms: 1,
        };
        fs::write(entry.join(MANIFEST), serde_json::to_vec(&manifest).unwrap()).unwrap();
        assert!(cache.lookup(&key, "A").is_none(), "module missing");
        fs::write(cache.module_path(&key, "A"), b"module").unwrap();
        assert_eq!(cache.lookup(&key, "A"), Some(manifest.clone()));
        assert!(cache.lookup(&key, "B").is_none(), "other assembly");

        let stale = Manifest {
            format: CACHE_FORMAT + 1,
            ..manifest
        };
        fs::write(entry.join(MANIFEST), serde_json::to_vec(&stale).unwrap()).unwrap();
        assert!(cache.lookup(&key, "A").is_none(), "other format");
    }

    #[test]
    fn completion_marker_needs_every_entry() {
        let directory = tempfile::tempdir().unwrap();
        let cache = cache(directory.path());
        let fingerprint = cache.input_fingerprint([&b"package 1"[..], b"compat"]);
        assert_ne!(
            fingerprint,
            cache.input_fingerprint([&b"package 2"[..], b"compat"])
        );
        assert!(!cache.is_marked_complete(&fingerprint));

        let key = cache.key(b"x", &[]);
        let manifest = Manifest {
            format: CACHE_FORMAT,
            assembly: "A".to_owned(),
            backend: Backend::Mono,
            stats: CompileStats::default(),
            compile_ms: 0,
        };
        let pending = AotPlan {
            images: vec![AotImage::new("A".to_owned(), key.clone(), None, Vec::new())],
        };
        assert!(cache.mark_complete(&fingerprint, &pending).is_err());

        let entry = cache.root().join(key.as_str());
        fs::create_dir_all(&entry).unwrap();
        fs::write(entry.join(MANIFEST), serde_json::to_vec(&manifest).unwrap()).unwrap();
        fs::write(cache.module_path(&key, "A"), b"module").unwrap();
        let complete = AotPlan {
            images: vec![AotImage::new(
                "A".to_owned(),
                key.clone(),
                Some(manifest),
                Vec::new(),
            )],
        };
        cache.mark_complete("old", &complete).unwrap();
        cache.mark_complete(&fingerprint, &complete).unwrap();
        assert!(cache.is_marked_complete(&fingerprint));
        assert!(!cache.is_marked_complete("old"), "replaced marker");

        fs::remove_file(cache.module_path(&key, "A")).unwrap();
        assert!(!cache.is_marked_complete(&fingerprint), "entry removed");
    }

    #[test]
    fn superseded_entries_of_the_same_assembly_are_removed() {
        let directory = tempfile::tempdir().unwrap();
        let cache = cache(directory.path());
        let mut keys = Vec::new();
        for (bytes, assembly) in [(&b"1"[..], "A"), (b"2", "A"), (b"3", "B")] {
            let key = cache.key(bytes, &[]);
            let entry = cache.root().join(key.as_str());
            fs::create_dir_all(&entry).unwrap();
            let manifest = Manifest {
                format: CACHE_FORMAT,
                assembly: assembly.to_owned(),
                backend: Backend::Mono,
                stats: CompileStats::default(),
                compile_ms: 0,
            };
            fs::write(entry.join(MANIFEST), serde_json::to_vec(&manifest).unwrap()).unwrap();
            keys.push(key);
        }
        cache.remove_superseded(&keys[1], "A");
        assert!(!cache.root().join(keys[0].as_str()).exists());
        assert!(cache.root().join(keys[1].as_str()).exists());
        assert!(cache.root().join(keys[2].as_str()).exists());
    }

    #[test]
    fn compiler_output_lists_jit_methods() {
        let output = "\
Mono Ahead of Time compiler - compiling assembly C:\\x\\A.dll
AOTID 0123
Skip (gshared failure): A.B:C<T> (T) (some reason)
Skip (disabled): A.B:D ()
Unable to compile method 'A.B:E ()' due to: 'Could not load type'.
Code: 10(1%) Info: 1(1%)
Compiled: 1234/1300 (94%), LLVM: 1200 (92%), No GOT slots: 1 (0%), Direct calls: 5 (10%)
";
        let stats = parse_compiler_output(output);
        assert_eq!(stats.methods, 1300);
        assert_eq!(stats.compiled, 1234);
        assert_eq!(stats.llvm, Some(1200));
        assert_eq!(
            stats.jit_methods,
            [
                "A.B:C<T> (T) (some reason)\tgshared failure",
                "A.B:D ()\tdisabled",
                "A.B:E ()\tCould not load type",
            ]
        );

        let plain = parse_compiler_output("Compiled: 7/9 (77%), No GOT slots: 0 (0%)\n");
        assert_eq!((plain.compiled, plain.methods, plain.llvm), (7, 9, None));
    }

    #[test]
    fn runtime_llvm_line() {
        assert!(runtime_has_llvm("Mono JIT\n\tLLVM:          yes(610)\n"));
        assert!(!runtime_has_llvm(
            "Mono JIT\n\tLLVM:          supported, not enabled.\n"
        ));
        assert!(!runtime_has_llvm("Mono JIT compiler version 6.12.0\n"));
    }

    #[test]
    fn load_log_counts_plan_modules() {
        let directory = tempfile::tempdir().unwrap();
        let cache = cache(directory.path());
        let key = cache.key(b"x", &[]);
        let module = cache.module_path(&key, "A").to_string_lossy().into_owned();
        let found = format!("AOT: image '{module}' found.");
        let log = AotLoadLog::from_messages([
            found.as_str(),
            "AOT: image 'C:/mono/lib/mscorlib.dll.dll' not found: missing",
            "AOT: module B.dll.dll is unusable: doesn't match assembly.",
        ]);
        assert_eq!(log.loaded, [module]);
        assert_eq!(log.rejected.len(), 1);
        let plan = AotPlan {
            images: vec![AotImage::new("A".to_owned(), key, None, Vec::new())],
        };
        assert_eq!(log.loaded_from(&cache, &plan), 1);
    }

    #[test]
    fn compile_without_pending_images_does_nothing() {
        let directory = tempfile::tempdir().unwrap();
        let cache = cache(directory.path());
        let compiler = AotCompiler::new(PathBuf::from("missing"), Vec::new(), Vec::new(), None);
        let summary = compiler
            .compile(&cache, &AotPlan::default(), |_| {})
            .unwrap();
        assert!(summary.compiled.is_empty() && summary.failed.is_empty());
    }

    #[test]
    fn verbatim_prefix_is_removed() {
        assert_eq!(
            strip_verbatim(PathBuf::from(r"\\?\C:\Users\a")),
            PathBuf::from(r"C:\Users\a")
        );
        assert_eq!(
            strip_verbatim(PathBuf::from(r"\\?\UNC\server\share")),
            PathBuf::from(r"\\server\share")
        );
        assert_eq!(
            strip_verbatim(PathBuf::from("/tmp/a")),
            PathBuf::from("/tmp/a")
        );
    }
}
