//! In-process host for managed CLI assemblies.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::{
    mpsc::{self, Sender},
    Arc, OnceLock,
};
use std::time::Duration;

use anyhow::{anyhow, ensure, Context, Result};

pub mod aot;
#[allow(unsafe_code)]
mod ffi;
mod legacy;
mod profiler;
pub mod scheduler;
mod script_time;
pub mod task_runtime;

pub use legacy::{
    read_legacy_install, saved_task_continuations, LegacyLoadReport, ReplacementStatus,
};

/// Environment variable with the default method replacement configuration.
///
/// The syntax is described in `docs/perf/replacements/README.md`, for example
/// `all`, `all=shadow` or `parse-float,-parse-int`. Unset or empty leaves every image unchanged.
pub const METHOD_REPLACEMENTS_ENV: &str = "OPENHOOD_REPLACEMENTS";
pub use script_time::legacy_script_ticks;

/// Value in a supported static managed method signature.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ManagedValue {
    Void,
    Bool(bool),
    I32(i32),
    I64(i64),
    Bytes(Vec<u8>),
}

/// A handle to the process-wide managed runtime.
///
/// Calls are serialized on its owning thread. Managed code executes with the process's
/// privileges. Use assemblies from trusted sources and keep Mono loaded until process exit.
pub struct ScriptHost {
    state: &'static Host,
    method_replacements: Option<String>,
}

type Reply<T> = Sender<Result<T>>;

enum Request {
    Load(Vec<u8>, Option<PathBuf>, Reply<()>),
    TakeAotMessages(Reply<Vec<String>>),
    Resolve(String, Reply<()>),
    MapNativeLibrary(String, PathBuf, Reply<()>),
    ResolveNativeMethods(Reply<usize>),
    Invoke(String, String, Vec<ManagedValue>, Reply<ManagedValue>),
}

struct Host {
    requests: Sender<Request>,
    profiler: Option<Arc<profiler::Profiler>>,
}

static HOST: OnceLock<Result<Host, String>> = OnceLock::new();

impl ScriptHost {
    /// Initializes or obtains Mono from the root specified by `OPENHOOD_MONO_DIR`.
    pub fn new() -> Result<Self> {
        Self::initialize(false)
    }

    /// Initializes Mono with method, allocation and GC instrumentation for a diagnostic run.
    /// Call in a fresh process before any other access to Mono.
    pub fn new_profiled() -> Result<Self> {
        Self::initialize(true)
    }

    /// Connects outer managed frame markers to the trusted local profiling bridge.
    /// Attach the same library used for native imports before starting the capture.
    pub fn attach_managed_profile_bridge(&self, library: &Path) -> Result<()> {
        self.profiler()?.attach_bridge(library)
    }

    /// Begins a single profiling window after assembly preparation has completed.
    pub fn start_profile(&self) -> Result<()> {
        ensure!(
            self.profiler()?.start_recording()?,
            "Mono profiling already started"
        );
        Ok(())
    }

    /// Ends the profiling window and returns its serializable statistics.
    pub fn finish_profile(&self) -> Result<impl serde::Serialize> {
        self.profiler()?.finish()
    }

    fn profiler(&self) -> Result<&Arc<profiler::Profiler>> {
        self.state
            .profiler
            .as_ref()
            .context("Mono profiling is disabled")
    }

    fn initialize(profile: bool) -> Result<Self> {
        let state = match HOST.get() {
            Some(state) => state,
            None => {
                let root = std::env::var_os("OPENHOOD_MONO_DIR")
                    .filter(|path| !path.is_empty())
                    .context("set OPENHOOD_MONO_DIR to the Mono installation root")?;
                let root = std::fs::canonicalize(root).context("locate the Mono installation")?;
                HOST.get_or_init(|| start(root, profile).map_err(|error| format!("{error:#}")))
            }
        }
        .as_ref()
        .map_err(|error| anyhow!("{error}"))?;
        ensure!(
            !profile || state.profiler.is_some(),
            "Mono already initialized without profiling"
        );
        Ok(Self {
            state,
            method_replacements: std::env::var(METHOD_REPLACEMENTS_ENV)
                .ok()
                .filter(|config| !config.trim().is_empty()),
        })
    }

    /// Registers an application image from memory. Framework libraries come from
    /// the configured Mono installation.
    pub fn load_assembly_from_memory(&mut self, bytes: &[u8]) -> Result<()> {
        self.request(|reply| Request::Load(bytes.to_vec(), None, reply))
    }

    /// Registers an application image from memory under a file name. Mono uses a
    /// precompiled module at `<image_name>` plus [`aot::MODULE_SUFFIX`] when one
    /// exists. The file named by `image_name` itself is never read.
    pub fn load_assembly_from_memory_named(
        &mut self,
        bytes: &[u8],
        image_name: &Path,
    ) -> Result<()> {
        self.request(|reply| Request::Load(bytes.to_vec(), Some(image_name.to_owned()), reply))
    }

    /// Returns and clears Mono's AOT loader messages, such as accepted and rejected
    /// precompiled modules. See [`aot::AotLoadLog`].
    pub fn take_aot_messages(&mut self) -> Result<Vec<String>> {
        self.request(Request::TakeAotMessages)
    }

    /// Resolves an assembly by simple name or by full CLR display name.
    pub fn resolve_reference(&mut self, display_name: &str) -> Result<()> {
        self.request(|reply| Request::Resolve(display_name.to_owned(), reply))
    }

    /// Maps a managed native import to an explicit local DLL before managed invocation.
    pub fn map_native_library(&mut self, module: &str, library: &Path) -> Result<()> {
        let library = std::fs::canonicalize(library).context("locate native import library")?;
        ensure!(library.is_file(), "native import library must be a file");
        self.request(|reply| Request::MapNativeLibrary(module.to_owned(), library, reply))
    }

    /// Resolves every import in registered images whose module was explicitly mapped.
    /// Does not execute imported functions or validate the managed wrapper's marshaling.
    pub fn resolve_mapped_native_imports(&mut self) -> Result<usize> {
        self.request(Request::ResolveNativeMethods)
    }

    /// Drives the configured managed task bridge through cumulative engine game time.
    ///
    /// The engine supplies time after applying speed, and can skip this call
    /// while paused. Call from the simulation driver: a dispatched worker must
    /// finish or yield before the bridge accepts another task.
    pub fn advance_managed_tasks(&mut self, game_elapsed: Duration) -> Result<u32> {
        let tick = i64::try_from(legacy_script_ticks(game_elapsed))
            .context("managed task horizon exceeds the supported range")?;
        let count = self.invoke_static(
            "OpenHood.Compat.ManagedTaskBridge",
            "AdvanceTo",
            &[ManagedValue::I64(tick)],
        )?;
        let ManagedValue::I32(count) = count else {
            anyhow::bail!("managed task bridge returned an unexpected result");
        };
        u32::try_from(count).context("managed task bridge returned a negative count")
    }

    /// Invokes a supported static managed method.
    pub fn invoke_static(
        &mut self,
        type_name: &str,
        method_name: &str,
        args: &[ManagedValue],
    ) -> Result<ManagedValue> {
        self.request(|reply| {
            Request::Invoke(
                type_name.to_owned(),
                method_name.to_owned(),
                args.to_vec(),
                reply,
            )
        })
    }

    fn request<T>(&self, build: impl FnOnce(Reply<T>) -> Request) -> Result<T> {
        let (reply, result) = mpsc::channel();
        self.state
            .requests
            .send(build(reply))
            .map_err(|_| anyhow!("Mono hosting thread stopped"))?;
        result.recv().context("Mono hosting thread stopped")?
    }
}

fn start(root: PathBuf, profile: bool) -> Result<Host> {
    ensure!(
        cfg!(all(windows, target_arch = "x86_64")),
        "S03 requires Windows x64"
    );
    let library = root.join("bin").join("mono-2.0-sgen.dll");
    let assemblies = root.join("lib");
    let config = root.join("etc");
    let profiler = profile.then(|| Arc::new(profiler::Profiler::new()));
    let runtime_profiler = profiler.clone();
    let (requests, queue) = mpsc::channel();
    let (ready, initialized) = mpsc::channel();
    std::thread::Builder::new()
        .name("openhood-mono".to_owned())
        .spawn(move || {
            let runtime = ffi::Runtime::new(&library, &assemblies, &config, runtime_profiler);
            let engine = runtime.map(|runtime| Engine {
                runtime,
                assemblies: BTreeMap::new(),
                native_libraries: BTreeSet::new(),
                invoked: false,
            });
            let mut engine = match engine {
                Ok(engine) => engine,
                Err(error) => {
                    let _ = ready.send(Err(error));
                    return;
                }
            };
            if ready.send(Ok(())).is_ok() {
                for request in queue {
                    engine.handle(request);
                }
            }
        })
        .context("start the Mono hosting thread")?;
    initialized
        .recv()
        .context("Mono initialization thread stopped")??;
    Ok(Host { requests, profiler })
}

struct LoadedAssembly {
    handle: ffi::Assembly,
    declared_types: Vec<String>,
    imports: Vec<oh_formats::clr::NativeMethod>,
}

struct Engine {
    runtime: ffi::Runtime,
    assemblies: BTreeMap<String, LoadedAssembly>,
    native_libraries: BTreeSet<String>,
    invoked: bool,
}

impl Engine {
    fn handle(&mut self, request: Request) {
        match request {
            Request::Load(bytes, image_name, reply) => {
                let _ = reply.send(self.load(&bytes, image_name.as_deref()));
            }
            Request::TakeAotMessages(reply) => {
                let _ = reply.send(Ok(self.runtime.take_aot_messages()));
            }
            Request::Resolve(name, reply) => {
                let _ = reply.send(self.runtime.resolve_reference(&name));
            }
            Request::MapNativeLibrary(module, library, reply) => {
                let _ = reply.send(self.map_native_library(module, library));
            }
            Request::ResolveNativeMethods(reply) => {
                self.invoked = true;
                let _ = reply.send(self.resolve_mapped_native_imports());
            }
            Request::Invoke(type_name, method, args, reply) => {
                self.invoked = true;
                let _ = reply.send(self.invoke(&type_name, &method, &args));
            }
        }
    }

    fn map_native_library(&mut self, module: String, library: PathBuf) -> Result<()> {
        ensure!(
            !self.invoked,
            "configure native imports before invoking managed code"
        );
        ensure!(
            !module.is_empty(),
            "native import module name must not be empty"
        );
        ensure!(
            !self.native_libraries.contains(&module),
            "native import module {module} is already mapped"
        );
        self.runtime.map_native_library(&module, &library)?;
        self.native_libraries.insert(module);
        Ok(())
    }

    fn load(&mut self, bytes: &[u8], image_name: Option<&Path>) -> Result<()> {
        let metadata = oh_formats::clr::inventory(bytes).context("read CLI assembly metadata")?;
        let identity = metadata.name.to_ascii_lowercase();
        ensure!(
            !matches!(identity.as_str(), "mscorlib" | "system" | "system.xml"),
            "framework assembly {} must be resolved from Mono",
            metadata.name
        );
        ensure!(
            !self.assemblies.contains_key(&identity),
            "assembly {} is already registered",
            metadata.name
        );
        let handle = self
            .runtime
            .load_assembly(bytes, &metadata.module, image_name)?;
        self.assemblies.insert(
            identity,
            LoadedAssembly {
                handle,
                declared_types: metadata.declared_types,
                imports: metadata.native_methods,
            },
        );
        Ok(())
    }

    fn resolve_mapped_native_imports(&self) -> Result<usize> {
        let mut resolved = 0;
        for assembly in self.assemblies.values() {
            for import in &assembly.imports {
                let Some(module) = &import.module else {
                    continue;
                };
                if !self.native_libraries.contains(module) {
                    continue;
                }
                self.runtime
                    .resolve_native_method(assembly.handle, import.metadata_token)
                    .with_context(|| {
                        format!("resolve {}.{} in {module}", import.class, import.name)
                    })?;
                resolved += 1;
            }
        }
        Ok(resolved)
    }

    fn invoke(&self, type_name: &str, method: &str, args: &[ManagedValue]) -> Result<ManagedValue> {
        let mut owners = self
            .assemblies
            .values()
            .filter(|assembly| assembly.declared_types.iter().any(|name| name == type_name));
        let owner = owners
            .next()
            .with_context(|| format!("unknown managed type {type_name}"))?;
        ensure!(
            owners.next().is_none(),
            "ambiguous managed type {type_name}"
        );
        self.runtime
            .invoke_static(owner.handle, type_name, method, args)?
            .with_context(|| format!("Mono could not resolve managed type {type_name}"))
    }
}
