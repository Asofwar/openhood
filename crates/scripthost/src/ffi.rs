//! Bindings to the classic Mono 6.12 embedding API.
//!
//! Mono owns the domain, loaded assemblies and managed objects. It receives
//! copied image data, so the caller's input buffer may be released after load.
//! The runtime library and domain stay resident until process exit. The host
//! creates and uses this wrapper on a single dedicated thread.

mod ffi_profiler;

use std::{
    ffi::{c_char, c_int, c_void, CStr, CString},
    marker::PhantomData,
    path::Path,
    ptr::{copy_nonoverlapping, null, null_mut, NonNull},
    rc::Rc,
    slice,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex, Once,
    },
};

use anyhow::{bail, ensure, Context, Result};
use libloading::Library;

use crate::{profiler::Profiler, ManagedValue};

enum MonoDomain {}
enum MonoImage {}
enum MonoAssembly {}
enum MonoAssemblyName {}
enum MonoClass {}
enum MonoMethod {}
enum MonoSignature {}
enum MonoType {}
enum MonoTableInfo {}
enum MonoObject {}
enum MonoArray {}

const IMAGE_OK: c_int = 0;
const METHOD_STATIC: u32 = 0x0010;
const METHOD_ABSTRACT: u32 = 0x0400;
const METHOD_PINVOKE: u32 = 0x2000;
const METHOD_INTERNAL_CALL: u32 = 0x1000;
const TABLE_GENERIC_PARAM: c_int = 0x2a;
const GENERIC_PARAM_OWNER: u32 = 2;
const TOKEN_ROW_MASK: u32 = 0x00ff_ffff;
const MAX_ARRAY_LENGTH: usize = i32::MAX as usize;

static INITIALIZED: AtomicBool = AtomicBool::new(false);

/// Upper bound of retained AOT trace messages; the loader logs a few per image.
const MAX_AOT_MESSAGES: usize = 4096;
static AOT_MESSAGES: Mutex<Vec<String>> = Mutex::new(Vec::new());

type LogCallback =
    unsafe extern "C" fn(*const c_char, *const c_char, *const c_char, c_int, *mut c_void);

/// Receives Mono's log output after initialization. Keeps the `aot` trace for
/// [`Runtime::take_aot_messages`] and prints every other message like Mono's
/// default handler.
unsafe extern "C" fn log_message(
    domain: *const c_char,
    _level: *const c_char,
    message: *const c_char,
    fatal: c_int,
    _user_data: *mut c_void,
) {
    let text = |pointer: *const c_char| {
        if pointer.is_null() {
            String::new()
        } else {
            // Mono passes NUL-terminated strings that live for the call.
            unsafe { CStr::from_ptr(pointer) }
                .to_string_lossy()
                .into_owned()
        }
    };
    let message = text(message);
    if fatal == 0 && message.starts_with("AOT: ") {
        if let Ok(mut messages) = AOT_MESSAGES.lock() {
            if messages.len() < MAX_AOT_MESSAGES {
                messages.push(message);
            }
        }
        return;
    }
    let domain = text(domain);
    if domain.is_empty() {
        eprintln!("{message}");
    } else {
        eprintln!("{domain}: {message}");
    }
    if fatal != 0 {
        std::process::abort();
    }
}

macro_rules! mono_api {
    ($($symbol:ident($($argument:ty),*) $(-> $result:ty)?;)+) => {
        struct Api {
            _library: Library,
            $($symbol: unsafe extern "C" fn($($argument),*) $(-> $result)?,)+
        }

        impl Api {
            unsafe fn load(path: &Path) -> Result<Self> {
                let library = unsafe { Library::new(path) }
                    .with_context(|| format!("could not load Mono at {}", path.display()))?;
                $(
                    let name = concat!(stringify!($symbol), "\0");
                    // Every symbol below has the C calling convention and signature
                    // declared by the Mono 6.12 public headers.
                    let $symbol = *unsafe { library.get(name.as_bytes()) }
                        .with_context(|| format!("Mono is missing {}", stringify!($symbol)))?;
                )+
                Ok(Self { _library: library, $($symbol,)+ })
            }
        }
    };
}

mono_api! {
    mono_set_dirs(*const c_char, *const c_char);
    mono_config_parse(*const c_char);
    mono_jit_init_version(*const c_char, *const c_char) -> *mut MonoDomain;
    mono_dllmap_insert(*mut MonoImage, *const c_char, *const c_char, *const c_char, *const c_char);
    mono_image_open_from_data_full(*mut c_char, u32, c_int, *mut c_int, c_int) -> *mut MonoImage;
    mono_image_open_from_data_with_name(*mut c_char, u32, c_int, *mut c_int, c_int, *const c_char) -> *mut MonoImage;
    mono_image_close(*mut MonoImage);
    mono_trace_set_log_handler(LogCallback, *mut c_void);
    mono_trace_set_level_string(*const c_char);
    mono_trace_set_mask_string(*const c_char);
    mono_image_strerror(c_int) -> *const c_char;
    mono_image_get_table_info(*mut MonoImage, c_int) -> *const MonoTableInfo;
    mono_image_get_table_rows(*mut MonoImage, c_int) -> c_int;
    mono_metadata_decode_row_col(*const MonoTableInfo, c_int, u32) -> u32;
    mono_assembly_load_from_full(*mut MonoImage, *const c_char, *mut c_int, c_int) -> *mut MonoAssembly;
    mono_assembly_get_image(*mut MonoAssembly) -> *mut MonoImage;
    mono_get_method(*mut MonoImage, u32, *mut MonoClass) -> *mut MonoMethod;
    mono_lookup_pinvoke_call(*mut MonoMethod, *mut *const c_char, *mut *const c_char) -> *mut c_void;
    mono_free(*mut c_void);
    mono_assembly_name_new(*const c_char) -> *mut MonoAssemblyName;
    mono_assembly_name_free(*mut MonoAssemblyName);
    mono_assembly_load(*mut MonoAssemblyName, *const c_char, *mut c_int) -> *mut MonoAssembly;
    mono_class_from_name(*mut MonoImage, *const c_char, *const c_char) -> *mut MonoClass;
    mono_class_get_image(*mut MonoClass) -> *mut MonoImage;
    mono_class_get_type_token(*mut MonoClass) -> u32;
    mono_class_get_methods(*mut MonoClass, *mut *mut c_void) -> *mut MonoMethod;
    mono_class_from_mono_type(*mut MonoType) -> *mut MonoClass;
    mono_class_get_element_class(*mut MonoClass) -> *mut MonoClass;
    mono_get_byte_class() -> *mut MonoClass;
    mono_class_get_name(*mut MonoClass) -> *const c_char;
    mono_class_get_namespace(*mut MonoClass) -> *const c_char;
    mono_method_get_name(*mut MonoMethod) -> *const c_char;
    mono_method_get_flags(*mut MonoMethod, *mut u32) -> u32;
    mono_method_get_token(*mut MonoMethod) -> u32;
    mono_method_signature(*mut MonoMethod) -> *mut MonoSignature;
    mono_signature_get_call_conv(*mut MonoSignature) -> u32;
    mono_signature_get_param_count(*mut MonoSignature) -> u32;
    mono_signature_get_params(*mut MonoSignature, *mut *mut c_void) -> *mut MonoType;
    mono_signature_get_return_type(*mut MonoSignature) -> *mut MonoType;
    mono_type_get_type(*mut MonoType) -> c_int;
    mono_type_is_byref(*mut MonoType) -> c_int;
    mono_runtime_invoke(*mut MonoMethod, *mut c_void, *mut *mut c_void, *mut *mut MonoObject) -> *mut MonoObject;
    mono_object_get_class(*mut MonoObject) -> *mut MonoClass;
    mono_object_unbox(*mut MonoObject) -> *mut c_void;
    mono_array_new(*mut MonoDomain, *mut MonoClass, usize) -> *mut MonoArray;
    mono_array_addr_with_size(*mut MonoArray, c_int, usize) -> *mut c_char;
    mono_array_length(*mut MonoArray) -> usize;
    mono_gchandle_new(*mut MonoObject, c_int) -> u32;
    mono_gchandle_get_target(u32) -> *mut MonoObject;
    mono_gchandle_free(u32);
}

/// A reference to an assembly registered in the single process-wide domain.
#[derive(Clone, Copy)]
pub(crate) struct Assembly(NonNull<MonoAssembly>);

pub(crate) struct Runtime {
    api: &'static Api,
    domain: NonNull<MonoDomain>,
    _thread: PhantomData<Rc<()>>,
}

pub(crate) struct ManagedProfileBridge {
    _library: Library,
    mark: unsafe extern "system" fn(u8),
}

impl ManagedProfileBridge {
    pub(crate) fn load(path: &Path) -> Result<Self> {
        let path = std::fs::canonicalize(path).context("locate managed profiling bridge")?;
        ensure!(path.is_file(), "managed profiling bridge must be a file");
        let path = path
            .to_str()
            .context("managed profiling bridge path must be UTF-8")?;
        let path = normalize_loader_path(path);
        // This is the same trusted OpenHood DLL selected for Mono's native imports.
        let library = unsafe { Library::new(&*path) }
            .with_context(|| format!("load managed profiling bridge at {path}"))?;
        let mark = *unsafe { library.get(b"oh_profile_managed_frame\0") }
            .context("native bridge is missing oh_profile_managed_frame")?;
        Ok(Self {
            _library: library,
            mark,
        })
    }

    pub(crate) fn mark(&self, phase: u8) {
        // The owning handle keeps the OpenHood export valid during each callback.
        unsafe { (self.mark)(phase) };
    }
}

impl Runtime {
    pub(crate) fn new(
        library: &Path,
        assemblies: &Path,
        config: &Path,
        profiler: Option<Arc<Profiler>>,
    ) -> Result<Self> {
        ensure!(library.is_absolute(), "Mono library path must be absolute");
        ensure!(
            assemblies.join("mono/4.5/mscorlib.dll").is_file(),
            "Mono 4.5 profile not found under {}",
            assemblies.display()
        );
        ensure!(
            config.join("mono/config").is_file(),
            "Mono configuration not found under {}",
            config.display()
        );
        let assemblies = c_path(assemblies)?;
        let config = c_path(config)?;
        // The caller selects an installed native runtime. Its exported entry
        // points are matched against the classic Mono API before initialization.
        let api = unsafe { Api::load(library)? };
        let profiler = profiler
            .map(|collector| {
                ffi_profiler::ProfilerApi::load(&api._library).map(|api| (api, collector))
            })
            .transpose()?;
        ensure!(
            !INITIALIZED.swap(true, Ordering::AcqRel),
            "Mono already initialized in this process"
        );
        // Mono's background threads can keep executing DLL code after this
        // wrapper returns or errors. Keep the DLL loaded for process lifetime.
        let api = Box::leak(Box::new(api));
        unsafe {
            (api.mono_set_dirs)(assemblies.as_ptr(), config.as_ptr());
            (api.mono_config_parse)(null());
        }
        if let Some((profiler_api, collector)) = profiler {
            // Allocator instrumentation must be enabled before Mono starts.
            profiler_api.install(api, collector)?;
        }
        let domain =
            unsafe { (api.mono_jit_init_version)(c"OpenHood".as_ptr(), c"v4.0.30319".as_ptr()) };
        Ok(Self {
            api,
            domain: NonNull::new(domain).context("Mono could not initialize the root domain")?,
            _thread: PhantomData,
        })
    }

    pub(crate) fn map_native_library(&self, module: &str, library: &Path) -> Result<()> {
        let module = CString::new(module)?;
        let path = library
            .to_str()
            .context("Mono library path must be UTF-8")?;
        // Classic Mono's Windows P/Invoke search rejects verbatim Win32 paths,
        // which std::fs::canonicalize returns even for ordinary drive paths.
        let path = normalize_loader_path(path);
        let library = CString::new(path.as_ref())?;
        // Mono copies the names. Null image and function names select a
        // process-wide library mapping, leaving export names unmodified.
        unsafe {
            (self.api.mono_dllmap_insert)(
                null_mut(),
                module.as_ptr(),
                null(),
                library.as_ptr(),
                null(),
            );
        }
        Ok(())
    }

    /// Loads an image from memory. With `image_name`, Mono names the image after
    /// that path and looks for a precompiled module next to it.
    pub(crate) fn load_assembly(
        &self,
        bytes: &[u8],
        name: &str,
        image_name: Option<&Path>,
    ) -> Result<Assembly> {
        ensure!(!bytes.is_empty(), "assembly {name} was empty");
        let length = u32::try_from(bytes.len()).context("assembly exceeds the Mono image limit")?;
        let image_name = image_name
            .map(|path| CString::new(normalize_loader_path(&path.to_string_lossy()).as_ref()))
            .transpose()?;
        let filename = match &image_name {
            Some(path) => path.clone(),
            None => CString::new(name)?,
        };
        let mut status = IMAGE_OK;
        if image_name.is_some() {
            // Keep Mono's normal logging untouched during a JIT-only boot.
            static AOT_TRACE: Once = Once::new();
            AOT_TRACE.call_once(|| unsafe {
                (self.api.mono_trace_set_log_handler)(log_message, null_mut());
                (self.api.mono_trace_set_mask_string)(c"aot".as_ptr());
                (self.api.mono_trace_set_level_string)(c"info".as_ptr());
            });
        }
        // Copy the input. Without a name Mono keys the image by its own storage
        // address: distinct assemblies may share the same metadata module name.
        // Named images use unique cache paths.
        let image = unsafe {
            match &image_name {
                Some(image_name) => (self.api.mono_image_open_from_data_with_name)(
                    bytes.as_ptr().cast_mut().cast(),
                    length,
                    1,
                    &mut status,
                    0,
                    image_name.as_ptr(),
                ),
                None => (self.api.mono_image_open_from_data_full)(
                    bytes.as_ptr().cast_mut().cast(),
                    length,
                    1,
                    &mut status,
                    0,
                ),
            }
        };
        if image.is_null() {
            bail!(
                "could not open image for {name}: {}",
                self.image_error(status)
            );
        }
        // Load gives the domain its own reference to the image. Release the
        // open call's reference, including when registering the assembly fails.
        let assembly = unsafe {
            let assembly =
                (self.api.mono_assembly_load_from_full)(image, filename.as_ptr(), &mut status, 0);
            let cached =
                !assembly.is_null() && (self.api.mono_assembly_get_image)(assembly) != image;
            (self.api.mono_image_close)(image);
            ensure!(!cached, "Mono already loaded a different image for {name}");
            assembly
        };
        NonNull::new(assembly).map(Assembly).with_context(|| {
            format!(
                "could not load assembly {name}: {}",
                self.image_error(status)
            )
        })
    }

    pub(crate) fn resolve_reference(&self, display_name: &str) -> Result<()> {
        let name = CString::new(display_name)?;
        let assembly_name = unsafe { (self.api.mono_assembly_name_new)(name.as_ptr()) };
        ensure!(
            !assembly_name.is_null(),
            "invalid assembly identity {display_name}"
        );
        let mut status = IMAGE_OK;
        let assembly = unsafe {
            let assembly = (self.api.mono_assembly_load)(assembly_name, null(), &mut status);
            (self.api.mono_assembly_name_free)(assembly_name);
            assembly
        };
        ensure!(
            !assembly.is_null(),
            "could not resolve {display_name}: {}",
            self.image_error(status)
        );
        Ok(())
    }

    pub(crate) fn resolve_native_method(&self, assembly: Assembly, token: u32) -> Result<()> {
        const PINVOKE: u32 = 0x2000;
        // The token comes from the exact loaded image's MethodDef table.
        let image = unsafe { (self.api.mono_assembly_get_image)(assembly.0.as_ptr()) };
        ensure!(!image.is_null(), "loaded assembly has no image");
        let method = unsafe { (self.api.mono_get_method)(image, token, null_mut()) };
        ensure!(
            !method.is_null(),
            "Mono did not find MethodDef {token:#010x}"
        );
        let flags = unsafe { (self.api.mono_method_get_flags)(method, null_mut()) };
        ensure!(
            flags & PINVOKE != 0,
            "MethodDef {token:#010x} is not a native import"
        );
        let mut error_class = null();
        let mut error_argument = null();
        let resolved = unsafe {
            (self.api.mono_lookup_pinvoke_call)(method, &mut error_class, &mut error_argument)
        };
        if resolved.is_null() {
            let detail = unsafe {
                let class = (!error_class.is_null())
                    .then(|| CStr::from_ptr(error_class).to_string_lossy().into_owned());
                let argument = (!error_argument.is_null()).then(|| {
                    let text = CStr::from_ptr(error_argument)
                        .to_string_lossy()
                        .into_owned();
                    // Mono transfers ownership of the error argument to the caller.
                    (self.api.mono_free)(error_argument.cast_mut().cast());
                    text
                });
                format!(
                    "{} {}",
                    class.as_deref().unwrap_or("unresolved"),
                    argument.as_deref().unwrap_or("")
                )
            };
            bail!("native import {token:#010x} failed: {detail}");
        }
        Ok(())
    }

    pub(crate) fn invoke_static(
        &self,
        assembly: Assembly,
        type_name: &str,
        method_name: &str,
        arguments: &[ManagedValue],
    ) -> Result<Option<ManagedValue>> {
        let (namespace, name) = type_name.rsplit_once('.').unwrap_or(("", type_name));
        let namespace = CString::new(namespace)?;
        // CLI inventories use '+' for nesting. Mono's name lookup uses '/'.
        let name = CString::new(name.replace('+', "/"))?;
        let method = CString::new(method_name)?;
        let kinds = arguments
            .iter()
            .map(Kind::from_argument)
            .collect::<Result<Vec<_>>>()?;

        // Class and method metadata belong to the loaded assembly. The runtime
        // owns those handles throughout this call and access stays on its thread.
        let class = unsafe {
            let image = (self.api.mono_assembly_get_image)(assembly.0.as_ptr());
            ensure!(!image.is_null(), "loaded assembly has no image");
            (self.api.mono_class_from_name)(image, namespace.as_ptr(), name.as_ptr())
        };
        if class.is_null() {
            return Ok(None);
        }

        let (method, return_kind) = unsafe { self.find_method(class, &method, &kinds) }?
            .with_context(|| {
                format!("no supported static overload for {type_name}.{method_name}")
            })?;

        let mut values = arguments
            .iter()
            .map(|value| Argument::new(self, value))
            .collect::<Result<Vec<_>>>()?;
        let mut params: Vec<_> = values.iter_mut().map(Argument::as_ptr).collect();
        let params = if params.is_empty() {
            null_mut()
        } else {
            params.as_mut_ptr()
        };
        let mut exception = null_mut();
        // Each pointer references the exact verified scalar type. The static
        // call has no receiver, and exceptions are returned through the out slot.
        let object =
            unsafe { (self.api.mono_runtime_invoke)(method, null_mut(), params, &mut exception) };
        if !exception.is_null() {
            let kind = unsafe { self.exception_type(exception) };
            bail!("{type_name}.{method_name} threw {kind}");
        }
        if return_kind == Kind::Void {
            return Ok(Some(ManagedValue::Void));
        }
        ensure!(
            !object.is_null(),
            "Mono returned null for a supported return type"
        );
        if return_kind == Kind::Bytes {
            // The exact byte[] signature was checked before invocation. A pin
            // keeps the array alive and stationary until Rust owns a copy.
            let array = unsafe { PinnedArray::new(self, object.cast()) }?;
            return Ok(Some(ManagedValue::Bytes(array.copy_bytes()?)));
        }
        // Read the boxed result immediately; the interior pointer does not
        // escape this method or survive another managed call.
        let value = unsafe { (self.api.mono_object_unbox)(object) };
        ensure!(!value.is_null(), "could not unbox Mono return value");
        let value = unsafe {
            match return_kind {
                Kind::Void | Kind::Bytes => unreachable!("handled before scalar unboxing"),
                Kind::Bool => ManagedValue::Bool(value.cast::<u8>().read() != 0),
                Kind::I32 => ManagedValue::I32(value.cast::<i32>().read_unaligned()),
                Kind::I64 => ManagedValue::I64(value.cast::<i64>().read_unaligned()),
            }
        };
        Ok(Some(value))
    }

    // The class and its image are live Mono metadata on the runtime thread.
    unsafe fn find_method(
        &self,
        class: *mut MonoClass,
        name: &CStr,
        args: &[Kind],
    ) -> Result<Option<(*mut MonoMethod, Kind)>> {
        let api = self.api;
        unsafe {
            let image = (api.mono_class_get_image)(class);
            let class_row = (api.mono_class_get_type_token)(class) & TOKEN_ROW_MASK;
            let table = (api.mono_image_get_table_info)(image, TABLE_GENERIC_PARAM);
            let rows = (api.mono_image_get_table_rows)(image, TABLE_GENERIC_PARAM);
            let owners: Vec<_> = (0..rows)
                .map(|row| (api.mono_metadata_decode_row_col)(table, row, GENERIC_PARAM_OWNER))
                .collect();
            // ECMA-335 II.24.2.6: TypeOrMethodDef uses 0 for a type and 1 for a method.
            ensure!(
                !owners.contains(&(class_row << 1)),
                "generic types are unsupported"
            );
            let mut iterator = null_mut();
            let mut found = None;
            loop {
                let method = (api.mono_class_get_methods)(class, &mut iterator);
                if method.is_null() {
                    break;
                }
                let method_name = (api.mono_method_get_name)(method);
                if method_name.is_null() || CStr::from_ptr(method_name) != name {
                    continue;
                }
                let mut impl_flags = 0;
                let flags = (api.mono_method_get_flags)(method, &mut impl_flags);
                let row = (api.mono_method_get_token)(method) & TOKEN_ROW_MASK;
                if flags & METHOD_STATIC == 0
                    || flags & (METHOD_ABSTRACT | METHOD_PINVOKE) != 0
                    || impl_flags & METHOD_INTERNAL_CALL != 0
                    || owners.contains(&((row << 1) | 1))
                {
                    continue;
                }
                let signature = (api.mono_method_signature)(method);
                if signature.is_null()
                    || (api.mono_signature_get_call_conv)(signature) != 0
                    || (api.mono_signature_get_param_count)(signature) as usize != args.len()
                {
                    continue;
                }
                let mut param = null_mut();
                if !args.iter().all(|arg| {
                    self.kind((api.mono_signature_get_params)(signature, &mut param)) == Some(*arg)
                }) {
                    continue;
                }
                if let Some(kind) = self.kind((api.mono_signature_get_return_type)(signature)) {
                    ensure!(found.is_none(), "ambiguous supported static overload");
                    found = Some((method, kind));
                }
            }
            Ok(found)
        }
    }

    unsafe fn kind(&self, ty: *mut MonoType) -> Option<Kind> {
        if ty.is_null() || unsafe { (self.api.mono_type_is_byref)(ty) } != 0 {
            return None;
        }
        match unsafe { (self.api.mono_type_get_type)(ty) } {
            0x01 => Some(Kind::Void),
            0x02 => Some(Kind::Bool),
            0x08 => Some(Kind::I32),
            0x0a => Some(Kind::I64),
            // A vector (SZARRAY) differs from a rank-one array with explicit bounds.
            0x1d => unsafe {
                let array = (self.api.mono_class_from_mono_type)(ty);
                (!array.is_null()
                    && (self.api.mono_class_get_element_class)(array)
                        == (self.api.mono_get_byte_class)())
                .then_some(Kind::Bytes)
            },
            _ => None,
        }
    }

    unsafe fn exception_type(&self, exception: *mut MonoObject) -> String {
        let class = unsafe { (self.api.mono_object_get_class)(exception) };
        if class.is_null() {
            return "managed exception".to_owned();
        }
        let name = unsafe { (self.api.mono_class_get_name)(class) };
        let namespace = unsafe { (self.api.mono_class_get_namespace)(class) };
        if name.is_null() {
            return "managed exception".to_owned();
        }
        let name = unsafe { CStr::from_ptr(name) }.to_string_lossy();
        if namespace.is_null() {
            return name.into_owned();
        }
        let namespace = unsafe { CStr::from_ptr(namespace) }.to_string_lossy();
        if namespace.is_empty() {
            name.into_owned()
        } else {
            format!("{namespace}.{name}")
        }
    }

    /// Returns and clears the AOT loader messages recorded so far.
    pub(crate) fn take_aot_messages(&self) -> Vec<String> {
        AOT_MESSAGES
            .lock()
            .map(|mut messages| std::mem::take(&mut *messages))
            .unwrap_or_default()
    }

    fn image_error(&self, status: c_int) -> String {
        let message = unsafe { (self.api.mono_image_strerror)(status) };
        if message.is_null() || status == IMAGE_OK {
            format!("image status {status}")
        } else {
            unsafe { CStr::from_ptr(message) }
                .to_string_lossy()
                .into_owned()
        }
    }
}

fn normalize_loader_path(path: &str) -> std::borrow::Cow<'_, str> {
    if let Some(unc) = path.strip_prefix(r"\\?\UNC\") {
        return format!(r"\\{unc}").into();
    }
    path.strip_prefix(r"\\?\")
        .filter(|rest| rest.as_bytes().get(1) == Some(&b':'))
        .unwrap_or(path)
        .into()
}

fn c_path(path: &Path) -> Result<CString> {
    CString::new(
        path.to_str()
            .with_context(|| format!("Mono path is not UTF-8: {}", path.display()))?,
    )
    .with_context(|| format!("Mono path contains a null byte: {}", path.display()))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Void,
    Bool,
    I32,
    I64,
    Bytes,
}

impl Kind {
    fn from_argument(value: &ManagedValue) -> Result<Self> {
        Ok(match value {
            ManagedValue::Void => bail!("void is not a valid method argument"),
            ManagedValue::Bool(_) => Self::Bool,
            ManagedValue::I32(_) => Self::I32,
            ManagedValue::I64(_) => Self::I64,
            ManagedValue::Bytes(_) => Self::Bytes,
        })
    }
}

enum Argument<'runtime> {
    Bool(u8),
    I32(i32),
    I64(i64),
    Bytes(PinnedArray<'runtime>),
}

impl<'runtime> Argument<'runtime> {
    fn new(runtime: &'runtime Runtime, value: &ManagedValue) -> Result<Self> {
        Ok(match value {
            ManagedValue::Void => bail!("void is not a valid method argument"),
            ManagedValue::Bool(value) => Self::Bool(u8::from(*value)),
            ManagedValue::I32(value) => Self::I32(*value),
            ManagedValue::I64(value) => Self::I64(*value),
            ManagedValue::Bytes(value) => Self::Bytes(PinnedArray::from_bytes(runtime, value)?),
        })
    }

    fn as_ptr(&mut self) -> *mut c_void {
        match self {
            Self::Bool(value) => std::ptr::from_mut(value).cast(),
            Self::I32(value) => std::ptr::from_mut(value).cast(),
            Self::I64(value) => std::ptr::from_mut(value).cast(),
            // Mono takes the object pointer directly for reference parameters.
            Self::Bytes(value) => value.array.as_ptr().cast(),
        }
    }
}

struct PinnedArray<'runtime> {
    runtime: &'runtime Runtime,
    handle: u32,
    array: NonNull<MonoArray>,
}

impl<'runtime> PinnedArray<'runtime> {
    // The pointer must be a live mono_array_new result or a just-returned byte[].
    unsafe fn new(runtime: &'runtime Runtime, array: *mut MonoArray) -> Result<Self> {
        ensure!(!array.is_null(), "Mono could not allocate byte[]");
        let handle = unsafe { (runtime.api.mono_gchandle_new)(array.cast(), 1) };
        ensure!(handle != 0, "Mono could not pin byte[]");
        let target = unsafe { (runtime.api.mono_gchandle_get_target)(handle) };
        let Some(array) = NonNull::new(target.cast()) else {
            unsafe { (runtime.api.mono_gchandle_free)(handle) };
            bail!("Mono lost pinned byte[]");
        };
        Ok(Self {
            runtime,
            handle,
            array,
        })
    }

    fn from_bytes(runtime: &'runtime Runtime, bytes: &[u8]) -> Result<Self> {
        ensure!(
            bytes.len() <= MAX_ARRAY_LENGTH,
            "byte[] exceeds Mono's array length limit"
        );
        let array = unsafe {
            (runtime.api.mono_array_new)(
                runtime.domain.as_ptr(),
                (runtime.api.mono_get_byte_class)(),
                bytes.len(),
            )
        };
        let array = unsafe { Self::new(runtime, array) }?;
        if !bytes.is_empty() {
            let target = array.element_zero()?;
            unsafe { copy_nonoverlapping(bytes.as_ptr(), target, bytes.len()) };
        }
        Ok(array)
    }

    fn copy_bytes(&self) -> Result<Vec<u8>> {
        let length = unsafe { (self.runtime.api.mono_array_length)(self.array.as_ptr()) };
        ensure!(
            length <= MAX_ARRAY_LENGTH,
            "returned byte[] exceeds Mono's array length limit"
        );
        if length == 0 {
            return Ok(Vec::new());
        }
        let mut bytes = Vec::new();
        bytes
            .try_reserve_exact(length)
            .context("could not reserve the returned byte[]")?;
        let data = self.element_zero()?;
        // The pinned array owns length contiguous byte elements.
        bytes.extend_from_slice(unsafe { slice::from_raw_parts(data, length) });
        Ok(bytes)
    }

    fn element_zero(&self) -> Result<*mut u8> {
        let data =
            unsafe { (self.runtime.api.mono_array_addr_with_size)(self.array.as_ptr(), 1, 0) };
        ensure!(!data.is_null(), "Mono returned no byte[] storage");
        Ok(data.cast())
    }
}

impl Drop for PinnedArray<'_> {
    fn drop(&mut self) {
        unsafe { (self.runtime.api.mono_gchandle_free)(self.handle) };
    }
}
