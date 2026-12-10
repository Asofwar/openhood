//! Resource lookup for the managed XML document loader.

use std::borrow::Cow;
use std::env;
use std::ffi::c_void;
use std::io::{self, Write};
use std::os::windows::ffi::OsStrExt;
use std::panic::catch_unwind;
use std::path::PathBuf;
use std::ptr::{self, null_mut};
use std::str;
use std::sync::{Mutex, OnceLock};

use anyhow::{anyhow, ensure, Context, Result};
use oh_dbpf::Tgi;
use oh_formats::species_definitions::{DynamicAvoidanceDefinitions, RESOURCE_KEY as SPECIES_KEY};
use oh_formats::{lot, types};
use types::XML;

use crate::name_guid_lookup::NameGuidLookup;
use crate::save_resource_scope;
use oh_vfs::{GameInstall, Vfs};

const MAX_XML_BYTES: usize = 64 * 1024 * 1024;
const PRODUCT_PACKS: [&str; 20] = [
    "EP1", "SP1", "EP2", "SP2", "EP3", "SP3", "EP4", "SP4", "EP5", "SP5", "EP6", "SP6", "SP7",
    "EP7", "EP8", "SP8", "EP9", "EP10", "SP9", "EP11",
];

type XmlParser = extern "system" fn(*const u8, usize) -> *mut c_void;

struct XmlResources {
    vfs: Vfs,
    name_guids: OnceLock<NameGuidLookup>,
    dynamic_avoidance: OnceLock<Option<DynamicAvoidanceDefinitions>>,
    parser: XmlParser,
    product_flags: u32,
}

static CONFIGURE: Mutex<()> = Mutex::new(());
static XML_RESOURCES: OnceLock<XmlResources> = OnceLock::new();

#[link(name = "ole32")]
extern "system" {
    fn CoTaskMemAlloc(bytes: usize) -> *mut c_void;
}

/// Mounts the installed packages and registers a parser thunk rooted for the process lifetime.
///
/// Returns 1 after registration or -1 on failure. The parser may use the byte
/// pointer only during the callback and owns the returned opaque handle.
#[no_mangle]
pub extern "system" fn oh_xml_enable(parser: Option<XmlParser>) -> i32 {
    #[cfg(feature = "tracy")]
    let _profile = crate::profile::native_call("oh-scriptcore::oh_xml_enable");
    catch_unwind(|| match configure(parser) {
        Ok(()) => 1,
        Err(error) => {
            let _ = writeln!(io::stderr().lock(), "Cannot enable XML lookup: {error:#}");
            -1
        }
    })
    .unwrap_or(-1)
}

fn configure(parser: Option<XmlParser>) -> Result<()> {
    let parser = parser.context("missing managed XML parser")?;
    let _configure = CONFIGURE
        .lock()
        .map_err(|_| anyhow!("XML configuration lock was poisoned"))?;
    ensure!(XML_RESOURCES.get().is_none(), "XML lookup already enabled");

    let game_path = configured_path("OPENHOOD_GAME_DIR")?;
    let scratch = configured_path("OPENHOOD_BOOT_SCRATCH")?;
    let installation = GameInstall::discover(&game_path)?;
    let product_flags = product_flags(|name| game_path.join(name).join("GameData").is_dir());
    let vfs = Vfs::with_cache(installation.sources().to_vec(), &scratch.join("xml-index"))?;
    XML_RESOURCES
        .set(XmlResources {
            vfs,
            name_guids: OnceLock::new(),
            dynamic_avoidance: OnceLock::new(),
            parser,
            product_flags,
        })
        .map_err(|_| anyhow!("XML lookup already enabled"))
}

fn installed_name_guids() -> Option<&'static NameGuidLookup> {
    let resources = XML_RESOURCES.get()?;
    Some(resources.name_guids.get_or_init(|| {
        NameGuidLookup::read(&resources.vfs).unwrap_or_else(|error| {
            let _ = writeln!(
                io::stderr().lock(),
                "Cannot prepare catalog name lookup: {error:#}"
            );
            NameGuidLookup::default()
        })
    }))
}

pub(crate) fn guid_by_name(name: Option<&str>) -> u64 {
    installed_name_guids().map_or(0, |lookup| lookup.by_name(name))
}

pub(crate) fn guid_by_name_hash(hash: u64) -> u64 {
    installed_name_guids().map_or(0, |lookup| lookup.by_hash(hash))
}

pub(super) fn read_installed_resource(key: Tgi) -> Result<Cow<'static, [u8]>> {
    find_installed_resource(key)?.with_context(|| format!("missing installed resource {key}"))
}

pub(super) fn find_installed_resource(key: Tgi) -> Result<Option<Cow<'static, [u8]>>> {
    let vfs = &XML_RESOURCES
        .get()
        .context("installed resources are unavailable")?
        .vfs;
    vfs.get(&key)
        .map(|resource| {
            vfs.read(&resource)
                .with_context(|| format!("read installed resource {key}"))
        })
        .transpose()
}

/// Reads the installed CAS definitions once and returns the Steam Rect ABI bytes.
pub(crate) fn dynamic_avoidance_rect(flags: u32) -> [u8; 16] {
    let Some(resources) = XML_RESOURCES.get() else {
        return [0; 16];
    };
    let definitions = resources.dynamic_avoidance.get_or_init(|| {
        let load = || -> Result<DynamicAvoidanceDefinitions> {
            let tables = resources
                .vfs
                .iter_type(SPECIES_KEY.type_id)
                .filter(|entry| entry.tgi().instance == SPECIES_KEY.instance)
                .filter_map(|entry| match resources.vfs.read(&entry) {
                    Ok(bytes) => Some(bytes),
                    Err(error) => {
                        let _ = writeln!(
                            io::stderr().lock(),
                            "Cannot read installed species definitions {}: {error:#}",
                            entry.tgi()
                        );
                        None
                    }
                })
                .collect::<Vec<_>>();
            Ok(DynamicAvoidanceDefinitions::read(
                tables.iter().map(|bytes| bytes.as_ref()),
            )?)
        };
        match load() {
            Ok(definitions) => Some(definitions),
            Err(error) => {
                let _ = writeln!(
                    io::stderr().lock(),
                    "Cannot load dynamic avoidance dimensions: {error:#}"
                );
                None
            }
        }
    });
    let Some(rect) = definitions
        .as_ref()
        .and_then(|definitions| definitions.rect(flags))
    else {
        crate::saved_native_reader::record_unimplemented(
            "RouteManager_GetDynamicAvoidanceFootprintRectForAgeSpecies",
        );
        return [0; 16];
    };
    let mut bytes = [0; 16];
    for (slot, value) in bytes.chunks_exact_mut(4).zip(rect) {
        slot.copy_from_slice(&value.to_le_bytes());
    }
    bytes
}

/// Returns the products detected when the local installation was mounted.
pub(crate) fn installed_product_flags() -> u32 {
    XML_RESOURCES
        .get()
        .map_or(0, |resources| resources.product_flags)
}

/// Supplies an explicitly selected installed world to the original command-line facade.
pub(crate) fn command_line_switch(flag: &str) -> *mut c_void {
    if flag.eq_ignore_ascii_case("SimulatorRandomSeed") {
        let Some(seed) = crate::random::configured_seed() else {
            return null_mut();
        };
        let units = (seed as i32).to_string().encode_utf16().collect::<Vec<_>>();
        return task_string(&units, 0u16).map_or(null_mut(), |value| value.cast());
    }
    if !flag.eq_ignore_ascii_case("worldFile") {
        return null_mut();
    }
    let Some(world) = env::var_os("OPENHOOD_BOOT_SAVE")
        .filter(|name| !name.is_empty())
        .or_else(|| env::var_os("OPENHOOD_BOOT_WORLD").filter(|name| !name.is_empty()))
    else {
        return null_mut();
    };
    let units = world.encode_wide().collect::<Vec<_>>();
    task_string(&units, 0u16).map_or(null_mut(), |value| value.cast())
}

/// Checks the installed VFS for the exact key in the Windows ResourceKey layout.
pub(crate) fn resource_exists(resource_key: [u8; 16]) -> i8 {
    let key = Tgi {
        type_id: u32::from_le_bytes(resource_key[..4].try_into().expect("resource type")),
        group: u32::from_le_bytes(resource_key[4..8].try_into().expect("resource group")),
        instance: u64::from_le_bytes(resource_key[8..].try_into().expect("resource instance")),
    };
    i8::from(resource_exists_by_key(&key))
}

fn resource_exists_by_key(key: &Tgi) -> bool {
    (key.type_id != XML && save_resource_scope::contains(key))
        || XML_RESOURCES
            .get()
            .is_some_and(|resources| resources.vfs.get(key).is_some())
}

pub(crate) fn read_saved_lot(lot_key: Tgi) -> Result<()> {
    let location = lot::companion_key(lot_key, types::LOT_LOCATION);
    ensure!(
        resource_exists_by_key(&lot_key) && resource_exists_by_key(&location),
        "saved lot resources are unavailable from world lookup"
    );
    save_resource_scope::with_resource(&lot_key, |bytes| {
        lot::parse_description(bytes)
            .context("parse saved lot description through world lookup")?;
        Ok(())
    })?
    .context("saved lot description is absent from the mounted world")?;
    save_resource_scope::with_resource(&location, |bytes| {
        ensure!(!bytes.is_empty(), "saved lot location resource is empty");
        Ok(())
    })?
    .context("saved lot location is absent from the mounted world")
}

fn product_flags(is_installed: impl Fn(&str) -> bool) -> u32 {
    PRODUCT_PACKS
        .iter()
        .enumerate()
        .filter(|(_, name)| is_installed(name))
        .fold(1, |flags, (index, _)| flags | (1 << (index + 1)))
}

fn configured_path(variable: &str) -> Result<PathBuf> {
    env::var_os(variable)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .with_context(|| format!("set {variable}"))
}

/// Resolves an installed XML key and returns the managed parser's opaque handle.
pub(crate) fn load_xml(instance: u64, group: u32, type_id: u32) -> *mut c_void {
    if type_id != XML {
        return null_mut();
    }
    let Some(resources) = XML_RESOURCES.get() else {
        return null_mut();
    };
    let key = Tgi {
        type_id,
        group,
        instance,
    };
    catch_unwind(|| match parse_resource(resources, key) {
        Ok(document) => document,
        Err(error) => {
            let _ = writeln!(io::stderr().lock(), "Cannot load XML {key}: {error:#}");
            null_mut()
        }
    })
    .unwrap_or(null_mut())
}

fn parse_resource(resources: &XmlResources, key: Tgi) -> Result<*mut c_void> {
    let Some(bytes) = read_resource(resources, key)? else {
        return Ok(null_mut());
    };
    Ok((resources.parser)(bytes.as_ptr(), bytes.len()))
}

/// Resolves an installed XML key for a Windows Mono LPStr return value.
pub(crate) fn load_xml_text(instance: u64, group: u32, type_id: u32) -> *const u8 {
    let Some(resources) = XML_RESOURCES.get().filter(|_| type_id == XML) else {
        return ptr::null();
    };
    let key = Tgi {
        type_id,
        group,
        instance,
    };
    catch_unwind(|| match lpstr_resource(resources, key) {
        Ok(text) => text,
        Err(error) => {
            let _ = writeln!(io::stderr().lock(), "Cannot read XML text {key}: {error:#}");
            ptr::null()
        }
    })
    .unwrap_or(ptr::null())
}

fn lpstr_resource(resources: &XmlResources, key: Tgi) -> Result<*const u8> {
    let Some(bytes) = read_resource(resources, key)? else {
        return Ok(ptr::null());
    };
    let text = decode_xml_text(&bytes)?;
    ensure!(!text.contains('\0'), "XML text contains a null character");
    Ok(task_string(text.as_bytes(), 0)?)
}

pub(crate) fn task_string<T: Copy>(units: &[T], terminator: T) -> Result<*mut T> {
    let bytes = (units.len() + 1) * std::mem::size_of::<T>();
    // Mono owns each marshaled native string and releases it with CoTaskMemFree.
    let result = unsafe { CoTaskMemAlloc(bytes) }.cast::<T>();
    ensure!(
        !result.is_null(),
        "cannot allocate a native string for Mono"
    );
    unsafe {
        ptr::copy_nonoverlapping(units.as_ptr(), result, units.len());
        result.add(units.len()).write(terminator);
    }
    Ok(result)
}

fn decode_xml_text(bytes: &[u8]) -> Result<Cow<'_, str>> {
    if let [0xff, 0xfe, rest @ ..] | [0xfe, 0xff, rest @ ..] = bytes {
        let little_endian = bytes[0] == 0xff;
        let words = rest.chunks_exact(2);
        ensure!(words.remainder().is_empty(), "truncated UTF-16 XML");
        let units = words
            .map(|pair| {
                let bytes = [pair[0], pair[1]];
                if little_endian {
                    u16::from_le_bytes(bytes)
                } else {
                    u16::from_be_bytes(bytes)
                }
            })
            .collect::<Vec<_>>();
        return Ok(Cow::Owned(String::from_utf16(&units)?));
    }
    let bytes = bytes.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(bytes);
    Ok(Cow::Borrowed(str::from_utf8(bytes)?))
}

fn read_resource(resources: &XmlResources, key: Tgi) -> Result<Option<Cow<'_, [u8]>>> {
    let Some(entry) = resources.vfs.get(&key) else {
        return Ok(None);
    };
    let bytes = resources.vfs.read(&entry)?;
    ensure!(
        (1..=MAX_XML_BYTES).contains(&bytes.len()),
        "unsupported XML resource size {}",
        bytes.len()
    );
    Ok(Some(bytes))
}

/// Reads a bounded resource from the installed archive view used by this boot.
pub(crate) fn installed_bytes(key: Tgi) -> Result<Option<Cow<'static, [u8]>>> {
    let Some(resources) = XML_RESOURCES.get() else {
        return Ok(None);
    };
    read_resource(resources, key)
}

#[cfg(test)]
mod tests {
    use super::{decode_xml_text, product_flags};

    #[test]
    fn product_masks_use_product_version_order_on_sparse_installs() {
        assert_eq!(product_flags(|_| false), 1);
        assert_eq!(product_flags(|_| true), 0x1f_ffff);
        assert_eq!(
            product_flags(|name| ["EP7", "SP9", "Store"].contains(&name)),
            0x08_4001
        );
    }

    #[test]
    fn decodes_supported_xml_text_encodings_for_mono() {
        assert_eq!(decode_xml_text(b"\xef\xbb\xbf<a/>").unwrap(), "<a/>");
        assert_eq!(decode_xml_text(b"\xff\xfe<\0a\0/\0>\0").unwrap(), "<a/>");
        assert_eq!(decode_xml_text(b"\xfe\xff\0<\0a\0/\0>").unwrap(), "<a/>");
        assert!(decode_xml_text(b"\xff\xfe<").is_err());
    }
}
