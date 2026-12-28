//! Resource lookup for the managed XML document loader.

use std::borrow::Cow;
use std::env;
use std::ffi::{c_void, OsString};
use std::io::{self, Write};
use std::os::windows::ffi::OsStrExt;
use std::panic::catch_unwind;
use std::path::PathBuf;
use std::ptr::{self, null_mut};
use std::str;
use std::sync::{Arc, Mutex, OnceLock};

use anyhow::{anyhow, ensure, Context, Result};
use oh_dbpf::Tgi;
use oh_formats::save_native::sacs::GRAPH_TYPE;
use oh_formats::species_definitions::{DynamicAvoidanceDefinitions, RESOURCE_KEY as SPECIES_KEY};
use oh_formats::{lot, sim_presets, types};
use types::XML;

use crate::name_guid_lookup::NameGuidLookup;
use crate::save_resource_scope;
#[cfg(native_stubs)]
use crate::saved_world_routing::WATER_BODIES;
use crate::sim_builder::user_outfits;
use oh_vfs::{GameInstall, Vfs};

mod cas_catalog;
pub(crate) mod name_map;
pub(crate) mod part_data;
mod preset_xml;
pub(crate) mod skin;
pub(crate) mod tcc;
pub(crate) mod user_presets;
pub(crate) use cas_catalog::{replacement_cas_part, select_cas_part, thumbnail_cas_part};

/// The script host makes no document and no string of a longer resource.
const MAX_SCRIPT_BYTES: usize = 2_048_000;

fn script_document_size(size: usize) -> bool {
    (1..=MAX_SCRIPT_BYTES).contains(&size)
}

const MAX_XML_BYTES: usize = 64 * 1024 * 1024;
pub(super) const PRODUCT_PACKS: [&str; 20] = [
    "EP1", "SP1", "EP2", "SP2", "EP3", "SP3", "EP4", "SP4", "EP5", "SP5", "EP6", "SP6", "SP7",
    "EP7", "EP8", "SP8", "EP9", "EP10", "SP9", "EP11",
];

/// Takes the bytes and the text that names their resource in the log.
type XmlParser = extern "system" fn(*const u8, usize, *const u16) -> *mut c_void;

pub(crate) mod game_paths;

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
    // The scripts read their documents from here; a failed mount must not
    // look like a game without tunings.
    player_vfs()?;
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

/// Mounts the installation once for the tests that share a process.
#[cfg(all(test, native_stubs))]
pub(super) fn configure_for_tests() -> Result<()> {
    extern "system" fn parsed(_: *const u8, _: usize, _: *const u16) -> *mut c_void {
        std::ptr::NonNull::dangling().as_ptr()
    }
    if XML_RESOURCES.get().is_none() {
        configure(Some(parsed))?;
    }
    Ok(())
}

/// Publish the product index at the same point as the resource view used
/// by GetProduct. A failed or incomplete mount never exposes this view.
pub(super) fn catalog_index() -> Option<&'static Vfs> {
    XML_RESOURCES.get().map(|resources| &resources.vfs)
}

fn installed_name_guids() -> Option<&'static NameGuidLookup> {
    let resources = XML_RESOURCES.get()?;
    // Enabling the lookup has mounted the packages of the player.
    NameGuidLookup::cached(&resources.name_guids, player_vfs().ok()?)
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

/// Catalog and audio resources use the player's mounted packages, including mod overrides.
pub(super) fn player_vfs() -> Result<&'static Vfs> {
    static PLAYER: OnceLock<Vfs> = OnceLock::new();
    static MOUNT: Mutex<()> = Mutex::new(());
    if let Some(vfs) = PLAYER.get() {
        return Ok(vfs);
    }
    let _guard = MOUNT
        .lock()
        .map_err(|_| anyhow!("player resource mount lock was poisoned"))?;
    if let Some(vfs) = PLAYER.get() {
        return Ok(vfs);
    }
    let game = configured_path("OPENHOOD_GAME_DIR")?;
    let cache = configured_path("OPENHOOD_BOOT_SCRATCH")?.join("player-index");
    let vfs = mount_player_vfs(&game, None, &cache)?;
    Ok(PLAYER.get_or_init(|| vfs))
}

/// Opens a separate owned index of the player's packages, for a worker pool
/// that needs its own [`Vfs`]. It reuses the shared index cache.
pub(crate) fn open_player_vfs() -> Result<Vfs> {
    // The shared mount writes the index cache first; this one then only reads it.
    player_vfs()?;
    let game = configured_path("OPENHOOD_GAME_DIR")?;
    let cache = configured_path("OPENHOOD_BOOT_SCRATCH")?.join("player-index");
    mount_player_vfs(&game, None, &cache)
}

fn mount_player_vfs(
    game: &std::path::Path,
    user: Option<&std::path::Path>,
    cache: &std::path::Path,
) -> Result<Vfs> {
    let install = GameInstall::discover_with_user_content(game, user)?;
    Vfs::with_cache(install.sources().to_vec(), cache)
}

#[cfg(test)]
pub(super) fn deleted_audio_stream(vfs: &Vfs, name: &str) -> Result<bool> {
    Ok(matches!(
        crate::object_audio::event_stream(vfs, name)?,
        crate::object_audio::EventStream::Deleted
    ))
}

pub(super) fn find_installed_resource(key: Tgi) -> Result<Option<Cow<'static, [u8]>>> {
    #[cfg(native_stubs)]
    if let Some(bytes) = crate::download_content::install::resource(key) {
        return Ok(Some(Cow::Owned(bytes)));
    }
    let resources = XML_RESOURCES
        .get()
        .context("installed resources are unavailable")?;
    // One object's catalog record is read like the original reads it, from the
    // game, the mods and the store. The lists of the catalog stay with the game.
    let vfs = if script_type(key.type_id) || key.type_id == types::OBJD {
        player_vfs()?
    } else {
        &resources.vfs
    };
    // A lookup opens the key or, when no package has it, its paired key.
    vfs.find(&key)
        .map(|resource| {
            vfs.read(&resource)
                .with_context(|| format!("read installed resource {key}"))
        })
        .transpose()
}

fn routing_dimensions(resources: &XmlResources) -> Option<&DynamicAvoidanceDefinitions> {
    resources
        .dynamic_avoidance
        .get_or_init(|| {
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
        })
        .as_ref()
}

/// No mounted CAS service leaves the controller dimensions unchanged.
#[cfg(native_stubs)]
pub(crate) fn steering_dimensions(flags: u32) -> Result<Option<[f32; 3]>> {
    XML_RESOURCES
        .get()
        .map(|resources| {
            routing_dimensions(resources)
                .and_then(|definitions| definitions.steering(flags))
                .context("unresolved steering dimensions")
        })
        .transpose()
}

/// Four original distances to an idle agent's sides, in its local frame.
#[cfg(native_stubs)]
pub(crate) fn steering_sides(flags: u32) -> Result<[f32; 4]> {
    XML_RESOURCES
        .get()
        .and_then(routing_dimensions)
        .and_then(|definitions| definitions.sides(flags))
        .context("unresolved steering body extents")
}

/// The sides of every body an agent can take from the installed species
/// table; `None` without the table or when a row has no sides.
#[cfg(native_stubs)]
pub(crate) fn every_steering_sides() -> Option<Vec<[f32; 4]>> {
    XML_RESOURCES
        .get()
        .and_then(routing_dimensions)?
        .every_sides()
        .collect()
}

/// The avoidance footprint and foot boundary use different columns of the
/// same selected CAS row, and may resolve independently across packages.
pub(crate) fn dynamic_avoidance_rect(flags: u32) -> [u8; 16] {
    species_rect(
        flags,
        "RouteManager_GetDynamicAvoidanceFootprintRectForAgeSpecies",
        DynamicAvoidanceDefinitions::sides,
    )
}

pub(crate) fn foot_boundary_rect(flags: u32) -> [u8; 16] {
    species_rect(
        flags,
        "RouteManager_GetFootBoundaryRectForAgeSpecies",
        DynamicAvoidanceDefinitions::rect,
    )
}

/// The foot boundary as half the width, the front, again the width and the
/// back edge. `None` when the packages disagree.
#[cfg(native_stubs)]
pub(crate) fn foot_boundary(flags: u32) -> Option<[f32; 4]> {
    let resources = XML_RESOURCES.get()?;
    routing_dimensions(resources)?.rect(flags)
}

/// How high the hips of a species stand. `None` when the packages disagree.
#[cfg(native_stubs)]
pub(crate) fn leg_height(flags: u32) -> Option<f32> {
    routing_dimensions(XML_RESOURCES.get()?)?.legs(flags)
}

fn species_rect(
    flags: u32,
    name: &'static str,
    get: fn(&DynamicAvoidanceDefinitions, u32) -> Option<[f32; 4]>,
) -> [u8; 16] {
    let Some(resources) = XML_RESOURCES.get() else {
        return [0; 16];
    };
    let Some(rect) = routing_dimensions(resources).and_then(|definitions| get(definitions, flags))
    else {
        crate::saved_native_reader::record_unimplemented(name);
        return [0; 16];
    };
    let mut bytes = [0; 16];
    for (slot, value) in bytes.chunks_exact_mut(4).zip(rect) {
        slot.copy_from_slice(&value.to_le_bytes());
    }
    bytes
}

/// Answer of [`water_bodies`].
#[cfg(native_stubs)]
type WaterBodies = Option<Result<[f32; 5], ()>>;

/// Widths of the bodies that keep their distance from objects in water. `None`
/// without the product that has them, an error when the installed definitions
/// do not tell them.
#[cfg(native_stubs)]
pub(crate) fn water_bodies() -> WaterBodies {
    #[cfg(test)]
    if let Some(widths) = TEST_WATER_BODIES.get() {
        return widths;
    }
    if installed_product_flags() & 0x4_0000 == 0 {
        return None;
    }
    let definitions = XML_RESOURCES.get().and_then(routing_dimensions);
    let mut widths = [0.0; 5];
    for (width, (flags, _)) in widths.iter_mut().zip(WATER_BODIES) {
        match definitions.and_then(|definitions| definitions.sides(flags)) {
            Some([_, _, side, _]) => *width = side,
            None => return Some(Err(())),
        }
    }
    Some(Ok(widths))
}

#[cfg(all(test, native_stubs))]
thread_local! {
    /// Takes the place of the answer of [`water_bodies`] when set.
    pub(crate) static TEST_WATER_BODIES: std::cell::Cell<Option<WaterBodies>> =
        const { std::cell::Cell::new(None) };
}

/// Returns the products detected when the local installation was mounted.
pub(crate) fn installed_product_flags() -> u32 {
    XML_RESOURCES
        .get()
        .map_or(0, |resources| resources.product_flags)
}

/// Answers the original command-line facade from the host's configuration.
pub(crate) fn command_line_switch(flag: &str) -> *mut c_void {
    switch_value(flag, |name| env::var_os(name))
        .and_then(|units| task_string(&units, 0u16).ok())
        .map_or(null_mut(), |value| value.cast())
}

/// The value of one switch, or `None` when the game started without it.
fn switch_value(flag: &str, var: impl Fn(&str) -> Option<OsString>) -> Option<Vec<u16>> {
    let wide = |value: OsString| value.encode_wide().collect();
    if flag.eq_ignore_ascii_case("generateThumbnails") {
        return var("OPENHOOD_BOOT_GENERATE_THUMBNAILS").map(wide);
    }
    if flag.eq_ignore_ascii_case("SimulatorRandomSeed") {
        let seed = crate::random::configured_seed()?;
        return Some((seed as i32).to_string().encode_utf16().collect());
    }
    // The game's own switch for a session without a player: its dialogs answer
    // at once instead of pausing the simulator. A player must see them.
    if flag.eq_ignore_ascii_case("nodialogs") {
        return var("OPENHOOD_LIVE_NO_DIALOGS")
            .filter(|value| value == "1")
            .map(wide);
    }
    if !flag.eq_ignore_ascii_case("worldFile") {
        return None;
    }
    var("OPENHOOD_BOOT_SAVE")
        .filter(|name| !name.is_empty())
        .or_else(|| var("OPENHOOD_BOOT_WORLD").filter(|name| !name.is_empty()))
        .map(wide)
}

/// `CASUtils_CASPartLoadImpl` returns the 72-byte
/// `CASPart` of a key found in the CAS part catalog.
pub(crate) fn cas_part_load(resource_key: [u8; 16]) -> [u8; 72] {
    cas_part(managed_key(resource_key))
}

pub(crate) fn managed_key(bytes: [u8; 16]) -> Tgi {
    Tgi {
        type_id: u32::from_le_bytes(bytes[..4].try_into().expect("resource type")),
        group: u32::from_le_bytes(bytes[4..8].try_into().expect("resource group")),
        instance: u64::from_le_bytes(bytes[8..].try_into().expect("resource instance")),
    }
}

pub(crate) fn managed_key_bytes(key: Option<Tgi>) -> [u8; 16] {
    let mut bytes = [0; 16];
    if let Some(key) = key {
        bytes[..4].copy_from_slice(&key.type_id.to_le_bytes());
        bytes[4..8].copy_from_slice(&key.group.to_le_bytes());
        bytes[8..].copy_from_slice(&key.instance.to_le_bytes());
    }
    bytes
}

pub(crate) fn cas_part(key: Tgi) -> [u8; 72] {
    if key.type_id != types::CASP {
        return [0; 72];
    }
    cas_catalog::installed()
        .and_then(|catalog| catalog.lookup(key))
        .unwrap_or([0; 72])
}

/// The requested key followed by the catalog fields in managed order.
fn cas_part_record(key: Tgi, casp: &oh_formats::casp::CasPart<'_>) -> [u8; 72] {
    use oh_formats::casp::Role;
    let mut part = [0; 72];
    let link = |role| {
        casp.links
            .iter()
            .find(|link| link.role == role)
            .and_then(|link| link.target)
    };
    // Version 9 and later give parts without a species bit the human one.
    let mut age_gender_species = casp.applicability;
    if age_gender_species & 0xCF00 == 0 {
        age_gender_species |= 0x100;
    }
    part[..16].copy_from_slice(&managed_key_bytes(Some(key)));
    part[16..20].copy_from_slice(&age_gender_species.to_le_bytes());
    part[20..24].copy_from_slice(&casp.category.0.to_le_bytes());
    part[24..28].copy_from_slice(&casp.clothing_flags.to_le_bytes());
    part[28..32].copy_from_slice(&casp.sort_priority.to_le_bytes());
    part[32..48].copy_from_slice(&managed_key_bytes(link(Role::Parent)));
    part[48..64].copy_from_slice(&managed_key_bytes(link(Role::Naked)));
    part
}

pub(crate) mod outfit;

/// Keep each parsed snapshot available even after the key leaves the Sim service.
static SIM_OUTFITS: Mutex<Vec<LoadedOutfit>> = Mutex::new(Vec::new());

struct LoadedOutfit {
    handles: Vec<u32>,
    source: Option<(Tgi, save_resource_scope::OutfitOrigin)>,
    bytes: Arc<[u8]>,
    rig: Option<Tgi>,
    data: Arc<sim_presets::Outfit>,
    edits: sim_presets::OutfitEdits,
}

impl LoadedOutfit {
    fn morphs(&self) -> [f32; 4] {
        self.edits.weights.unwrap_or_else(|| {
            let appearance = &self.data.appearance;
            let [a, b, c] = appearance.body_weights.unwrap_or_default();
            [a, b, c, appearance.morph_d.unwrap_or_default()]
        })
    }
}

pub(super) fn outfit_rig(flags: u32) -> Option<Tgi> {
    routing_dimensions(XML_RESOURCES.get()?)?.outfit_rig(flags)
}

/// Why the age and species flags of a Steering component are not known.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum SteeringRefusal {
    /// The Species Definitions table is not mounted or cannot be read.
    SpeciesTable,
    /// The rows naming the rig differ and which one comes first is not settled.
    SharedRig,
}

impl SteeringRefusal {
    /// The `reason=` value of the route trace.
    pub(crate) fn reason(self) -> &'static str {
        match self {
            Self::SpeciesTable => "species_table",
            Self::SharedRig => "shared_rig",
        }
    }
}

/// The age and species flags a Sim's Steering component reads from its rig.
pub(crate) fn rig_steering_flags(rig: Tgi) -> Result<u32, SteeringRefusal> {
    XML_RESOURCES
        .get()
        .and_then(routing_dimensions)
        .ok_or(SteeringRefusal::SpeciesTable)?
        .rig_flags(rig)
        .ok_or(SteeringRefusal::SharedRig)
}

/// The managed return value is type, group, instance, including a zero key on a miss.
pub(crate) fn sim_rig_key(flags: u32) -> [u8; 16] {
    managed_key_bytes(
        XML_RESOURCES
            .get()
            .and_then(routing_dimensions)
            .and_then(|table| table.rig(flags)),
    )
}

pub(crate) fn sim_outfit_rig_key(handle: u32) -> [u8; 16] {
    managed_key_bytes(with_sim_outfit(handle, |outfit| outfit.rig).flatten())
}

/// Resolve an exact outfit before the managed constructor can release its resource handle.
pub(super) fn with_outfit<R>(key: Tgi, read: impl Fn(&[u8]) -> Result<R>) -> Result<R> {
    with_outfit_source(key, |bytes, origin| {
        let source = (key, origin);
        let edits = SIM_OUTFITS
            .lock()
            .map_err(|_| anyhow!("outfit handle lock is poisoned"))?
            .iter()
            .find(|entry| entry.source.as_ref() == Some(&source))
            .filter(|entry| !entry.edits.is_empty())
            .map(|entry| entry.edits.clone());
        match edits {
            Some(edits) => read(&edits.snapshot(bytes)?),
            None => read(bytes),
        }
    })
}

/// The key a Sim component keeps for a requested outfit. An absent outfit is
/// looked up once more with the group's top byte folded into its low bits;
/// `None` when neither key names a resource, and the component then keeps the
/// requested key.
pub(super) fn find_outfit(key: Tgi) -> Result<Option<Tgi>> {
    find_outfit_in(key, outfit_present)
}

fn find_outfit_in(key: Tgi, present: impl Fn(Tgi) -> Result<bool>) -> Result<Option<Tgi>> {
    if present(key)? {
        return Ok(Some(key));
    }
    let retry = Tgi {
        group: (key.group & 0x00FF_FFFF) ^ (key.group >> 24),
        ..key
    };
    Ok((retry != key && present(retry)?).then_some(retry))
}

/// Whether [`with_outfit`] finds the outfit in any of its sources.
fn outfit_present(key: Tgi) -> Result<bool> {
    ensure!(
        user_outfits::is_outfit(key.type_id),
        "invalid outfit key {key}"
    );
    if save_resource_scope::with_outfit_origin(&key, |_, _| Ok(()))?.is_some()
        || user_outfits::data(key).is_some()
    {
        return Ok(true);
    }
    #[cfg(native_stubs)]
    if crate::download_content::source::saved_resource(key).is_some() {
        return Ok(true);
    }
    Ok(player_vfs()?.get(&key).is_some())
}

fn with_outfit_source<R>(
    key: Tgi,
    read: impl Fn(&[u8], save_resource_scope::OutfitOrigin) -> Result<R>,
) -> Result<R> {
    ensure!(
        user_outfits::is_outfit(key.type_id),
        "invalid outfit key {key}"
    );
    if let Some(value) = save_resource_scope::with_outfit_origin(&key, &read)? {
        return Ok(value);
    }
    if let Some(data) = user_outfits::data(key) {
        return read(
            &data,
            save_resource_scope::OutfitOrigin::Cached(Arc::downgrade(&data)),
        );
    }
    with_installed_cas_resource(key, |bytes| {
        read(bytes, save_resource_scope::OutfitOrigin::Installed)
    })
}

/// A saved object can override an installed resource with the same complete key.
fn with_cas_resource<R>(key: Tgi, read: impl Fn(&[u8]) -> Result<R>) -> Result<R> {
    if let Some(value) = save_resource_scope::with_resource(&key, &read)? {
        return Ok(value);
    }
    with_installed_cas_resource(key, read)
}

fn with_installed_cas_resource<R>(key: Tgi, read: impl FnOnce(&[u8]) -> Result<R>) -> Result<R> {
    #[cfg(native_stubs)]
    if let Some(data) = crate::download_content::source::saved_resource(key) {
        return read(&data);
    }
    ensure!(
        !user_presets::removed_color(key),
        "removed color resource {key}"
    );
    let vfs = player_vfs()?;
    let entry = vfs
        .get(&key)
        .with_context(|| format!("CAS resource {key} is absent"))?;
    read(&vfs.read(&entry)?)
}

/// The script parses the unmodified stream. A missing stream is null, while
/// an open stream with no bytes still returns an array with a zero count.
pub(crate) fn color_info(resource_key: [u8; 16]) -> *mut c_void {
    with_cas_resource(managed_key(resource_key), counted_bytes).unwrap_or(null_mut())
}

/// Native callers own a VT_UI1 SAFEARRAY, including for empty streams.
pub(crate) fn raw_color_info(resource_key: [u8; 16]) -> *mut c_void {
    with_cas_resource(
        managed_key(resource_key),
        crate::native::safearray::allocate_allow_empty,
    )
    .unwrap_or(null_mut())
}

pub(crate) fn counted_bytes(data: &[u8]) -> Result<*mut c_void> {
    let length = data
        .len()
        .checked_add(size_of::<i32>())
        .context("byte array overflow")?;
    ensure!(
        length <= i32::MAX as usize,
        "color resource exceeds Mono array size"
    );
    // The alias marshaler owns this block until it has copied the payload,
    // then releases it with FreeCoTaskMem, including on conversion errors.
    let block = unsafe { CoTaskMemAlloc(length) };
    ensure!(!block.is_null(), "cannot allocate color resource for Mono");
    // SAFETY: the allocation has room and alignment for the length and for
    // every following byte. The package remains borrowed for the entire copy.
    unsafe {
        block.cast::<i32>().write(data.len() as i32);
        ptr::copy_nonoverlapping(
            data.as_ptr(),
            block.cast::<u8>().add(size_of::<i32>()),
            data.len(),
        );
    }
    Ok(block)
}

/// `CASUtils_SimOutfitLoadImpl` loads a SIMO from the saved
/// world or the mounted packages and returns 0 when none parses.
pub(crate) fn sim_outfit_load(resource_key: [u8; 16]) -> u32 {
    let key = managed_key(resource_key);
    with_outfit_source(key, |bytes, origin| {
        let mut outfit = sim_presets::parse_simo(bytes)?;
        // The scripts see the parts that the Sim really wears.
        if let Ok(vfs) = player_vfs() {
            oh_assets::game_character::replace_missing_parts(vfs, &mut outfit);
        }
        let flags = outfit.appearance.age_gender_species();
        Ok(register_outfit_source(
            outfit,
            outfit_rig(flags),
            Some((key, origin)),
            bytes,
        ))
    })
    .unwrap_or_default()
}

#[cfg(test)]
fn register_sim_outfit(data: sim_presets::Outfit, rig: Option<Tgi>) -> u32 {
    register_outfit_source(data, rig, None, &[])
}

fn register_outfit_source(
    data: sim_presets::Outfit,
    rig: Option<Tgi>,
    source: Option<(Tgi, save_resource_scope::OutfitOrigin)>,
    bytes: &[u8],
) -> u32 {
    let Ok(mut outfits) = SIM_OUTFITS.lock() else {
        return 0;
    };
    let handle = crate::resource_handle::allocate();
    if handle == 0 {
        return 0;
    }
    if source.is_some() {
        if let Some(existing) = outfits.iter_mut().find(|entry| entry.source == source) {
            existing.handles.push(handle);
            return handle;
        }
    }
    outfits.push(LoadedOutfit {
        handles: vec![handle],
        source,
        bytes: Arc::from(bytes),
        rig,
        data: Arc::new(data),
        edits: sim_presets::OutfitEdits::default(),
    });
    handle
}

fn with_sim_outfit<R>(handle: u32, read: impl FnOnce(&LoadedOutfit) -> R) -> Option<R> {
    let outfits = SIM_OUTFITS.lock().ok()?;
    outfits
        .iter()
        .find(|entry| entry.handles.contains(&handle))
        .map(read)
}

/// The handle can be stale or refer to a different kind of resource.
pub(crate) fn sim_outfit_age_gender_species(handle: u32) -> u32 {
    with_sim_outfit(handle, |outfit| outfit.data.appearance.age_gender_species()).unwrap_or(0)
}

/// `CASUtils_SimOutfitGetNumPartsImpl`.
pub(crate) fn sim_outfit_part_count(handle: u32) -> u32 {
    with_sim_outfit(handle, |outfit| outfit.data.parts.len() as u32).unwrap_or(0)
}

/// `CASUtils_SimOutfitGetPartImpl` returns a zero part for an empty slot or an index
/// past the end. Otherwise the slot key goes to the catalog.
pub(crate) fn sim_outfit_part(handle: u32, index: u32) -> [u8; 72] {
    with_sim_outfit(handle, |outfit| {
        outfit
            .data
            .parts
            .get(index as usize)
            .and_then(|part| part.key)
    })
    .flatten()
    .map_or([0; 72], cas_part)
}

/// `CASUtils_SimOutfitFreeImpl`.
pub(crate) fn sim_outfit_free(handle: u32) {
    if let Ok(mut outfits) = SIM_OUTFITS.lock() {
        if let Some((index, slot)) = outfits.iter().enumerate().find_map(|(i, entry)| {
            entry
                .handles
                .iter()
                .position(|&h| h == handle)
                .map(|slot| (i, slot))
        }) {
            outfits[index].handles.swap_remove(slot);
            if outfits[index].handles.is_empty() {
                outfits.swap_remove(index);
            }
            crate::resource_handle::release(handle);
        }
    }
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

/// Whether a lookup of the key finds a resource in the installed packages,
/// under the key or its paired key, or `None` before the game lookup is
/// ready.
pub(crate) fn installed_resource_exists(key: &Tgi) -> Option<bool> {
    XML_RESOURCES
        .get()
        .map(|resources| resources.vfs.find(key).is_some())
}

/// The UI can also load memory images before any save is written.
pub(crate) fn image_resource_exists(key: &Tgi) -> Option<bool> {
    #[cfg(native_stubs)]
    if crate::thumbnail_manager::pregeneration::packed(*key).is_some() {
        return Some(true);
    }
    if crate::household_thumbnails::is_image(*key) {
        if save_resource_scope::household_image_evicted(*key) {
            return Some(false);
        }
        if save_resource_scope::contains(key) {
            return Some(true);
        }
    }
    if (crate::photo_resource::is_photo(key)
        || crate::recording::is_video(key)
        || crate::sculpture::is_sculpture(key))
        && save_resource_scope::contains(key)
    {
        return Some(true);
    }
    installed_resource_exists(key)
}

/// Documents, tunings and state graphs: what the scripts read from the
/// packages of the game, the mods and the store together. The original reads
/// every type so; here the lists of the catalog and the species still come
/// from the game alone. One catalog record asked for by its key does not, see
/// [`find_installed_resource`].
fn script_type(type_id: u32) -> bool {
    [XML, types::ITUN, GRAPH_TYPE].contains(&type_id)
}

fn from_player(type_id: u32) -> bool {
    script_type(type_id)
        || type_id == types::CASP
        || user_outfits::is_outfit(type_id)
        || user_presets::color_type(type_id)
}

fn resource_packages(type_id: u32) -> Option<&'static Vfs> {
    if from_player(type_id) {
        return player_vfs().ok();
    }
    XML_RESOURCES.get().map(|resources| &resources.vfs)
}

pub(crate) fn resource_exists_by_key(key: &Tgi) -> bool {
    #[cfg(native_stubs)]
    if crate::download_content::install::contains(key) {
        return true;
    }
    save_resource_scope::contains(key)
        || user_outfits::contains(key)
        || user_presets::has_color(*key)
        || (!user_presets::removed_color(*key)
            && resource_packages(key.type_id).is_some_and(|packages| packages.get(key).is_some()))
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

/// Product mask for the base game and the packs present in an installation.
pub(super) fn product_flags(is_installed: impl Fn(&str) -> bool) -> u32 {
    PRODUCT_PACKS
        .iter()
        .enumerate()
        .filter(|(_, name)| is_installed(name))
        .fold(1, |flags, (index, _)| flags | (1 << (index + 1)))
}

/// Reads a loose file of the game installation, such as the shared sky
/// settings in `GameData/Shared/NonPackaged/Ini`.
#[cfg(native_stubs)]
pub(crate) fn game_file(relative: &str) -> Option<Vec<u8>> {
    std::fs::read(configured_path("OPENHOOD_GAME_DIR").ok()?.join(relative)).ok()
}

fn configured_path(variable: &str) -> Result<PathBuf> {
    env::var_os(variable)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .with_context(|| format!("set {variable}"))
}

/// Resolves an installed key and returns the managed parser's opaque handle.
///
/// Lookup uses the full key without restricting the resource type because
/// dream trees (`0x0604ABDA`) also contain XML documents.
pub(crate) fn load_xml(instance: u64, group: u32, type_id: u32) -> *mut c_void {
    let Some(resources) = XML_RESOURCES.get() else {
        return null_mut();
    };
    let key = Tgi {
        type_id,
        group,
        instance,
    };
    let load = || {
        let own = save_resource_scope::with_resource(&key, |bytes| {
            Ok(parse_xml(resources.parser, bytes, &format!("{key} world")))
        })?;
        own.map_or_else(|| parse_resource(player_vfs()?, resources.parser, key), Ok)
    };
    catch_unwind(|| match load() {
        Ok(document) => document,
        Err(error) => {
            let _ = writeln!(io::stderr().lock(), "Cannot load XML {key}: {error:#}");
            null_mut()
        }
    })
    .unwrap_or(null_mut())
}

fn parse_xml(parser: XmlParser, bytes: &[u8], source: &str) -> *mut c_void {
    let source: Vec<u16> = source.encode_utf16().chain([0]).collect();
    parser(bytes.as_ptr(), bytes.len(), source.as_ptr())
}

fn parse_resource(packages: &Vfs, parser: XmlParser, key: Tgi) -> Result<*mut c_void> {
    let Some(bytes) = read_resource(packages, key)? else {
        return Ok(null_mut());
    };
    let package = packages
        .find(&key)
        .and_then(|row| Some(packages.source(&row)?.0.display().to_string()))
        .unwrap_or_default();
    Ok(parse_xml(
        parser,
        &bytes,
        &format!("{key} package={package:?}"),
    ))
}

/// Resolves an installed XML key for a Windows Mono LPStr return value.
pub(crate) fn load_xml_text(instance: u64, group: u32, type_id: u32) -> *const u8 {
    if XML_RESOURCES.get().is_none() {
        return ptr::null();
    }
    let key = Tgi {
        type_id,
        group,
        instance,
    };
    catch_unwind(|| match document_text(key) {
        Ok(text) => text,
        Err(error) => {
            let _ = writeln!(io::stderr().lock(), "Cannot read XML text {key}: {error:#}");
            ptr::null()
        }
    })
    .unwrap_or(ptr::null())
}

fn document_text(key: Tgi) -> Result<*const u8> {
    match save_resource_scope::with_resource(&key, script_text)? {
        Some(text) => Ok(text),
        None => lpstr_resource(player_vfs()?, key),
    }
}

fn lpstr_resource(packages: &Vfs, key: Tgi) -> Result<*const u8> {
    let Some(bytes) = read_resource(packages, key)? else {
        return Ok(ptr::null());
    };
    script_text(&bytes)
}

/// The original copies the text up to the first zero byte.
fn script_text(bytes: &[u8]) -> Result<*const u8> {
    let text = decode_xml_text(bytes)?;
    let text = text.split('\0').next().unwrap_or_default();
    Ok(task_string(text.as_bytes(), 0)?)
}

/// Every key of a type that `resource_exists` finds: the installed packages
/// and the mounted world.
pub(crate) fn keys_of_type(type_id: u32) -> Vec<Tgi> {
    // A part search enumerates every mounted CASP key, even if the part
    // cannot be used by this installation's product mask.
    let mut keys: Vec<Tgi> = resource_packages(type_id)
        .into_iter()
        .flat_map(|vfs| vfs.iter_type(type_id))
        .map(|row| row.tgi())
        .collect();
    if user_outfits::is_outfit(type_id) {
        keys.extend(user_outfits::keys(type_id));
    }
    if user_presets::color_type(type_id) {
        keys.retain(|&k| !user_presets::removed_color(k));
        keys.extend(user_presets::color_keys(type_id));
    }
    keys.extend(save_resource_scope::keys_of_type(type_id));
    keys
}

/// The manager compares the instance low word before the high word,
/// then group and type. The output slot advances even for a failed load.
fn simulation_words(mut keys: Vec<Tgi>, mut readable: impl FnMut(Tgi) -> bool) -> Vec<u32> {
    keys.sort_unstable_by_key(|k| (k.instance as u32, k.instance >> 32, k.group, k.type_id));
    keys.dedup();
    let mut words = Vec::with_capacity(keys.len() * 2);
    for key in keys {
        let value = if readable(key) { key.instance } else { 0 };
        words.extend([value as u32, (value >> 32) as u32]);
    }
    words
}

fn mounted_simulation_words() -> Result<Vec<u32>> {
    let vfs = player_vfs()?;
    let mut keys: Vec<_> = vfs
        .iter_type(types::OBJK)
        .map(|entry| entry.tgi())
        .collect();
    keys.extend(save_resource_scope::keys_of_type(types::OBJK));
    let words = simulation_words(keys, |key| {
        let valid = |data: &[u8]| oh_formats::objd::parse_objk_visibility(data).is_ok();
        if save_resource_scope::contains(&key) {
            return save_resource_scope::with_resource(&key, |data| Ok(valid(data)))
                .ok()
                .flatten()
                .unwrap_or(false);
        }
        vfs.get(&key)
            .and_then(|item| vfs.read(&item).ok())
            .is_some_and(|data| valid(&data))
    });
    Ok(words)
}

pub(crate) fn simulation_keys() -> *mut c_void {
    mounted_simulation_words()
        .and_then(|words| crate::slots::allocate_counted_words(&words))
        .unwrap_or(null_mut())
}

pub(crate) fn simulation_keys_array() -> *mut c_void {
    mounted_simulation_words()
        .and_then(|words| crate::native::safearray::allocate_pairs(&words))
        .unwrap_or_else(|error| {
            let _ = writeln!(
                io::stderr().lock(),
                "Cannot return simulation keys: {error:#}"
            );
            null_mut()
        })
}

/// One slot per mounted database, in the same order as the indexed reads.
pub(crate) fn count_resources(instance: u64, group: u32, type_id: u32) -> u32 {
    let key = Tgi {
        type_id,
        group,
        instance,
    };
    let saved = save_resource_scope::contains(&key);
    u32::from(saved)
        + u32::from(user_outfits::contains(&key))
        + resource_packages(type_id)
            .map_or(0, |vfs| counted_resource(vfs, type_id, group, instance))
}

fn counted_resource(vfs: &Vfs, type_id: u32, group: u32, instance: u64) -> u32 {
    let key = Tgi {
        type_id,
        group,
        instance,
    };
    vfs.copy_count(&key).unwrap_or_else(|error| {
        eprintln!("Cannot count sources of {key}: {error:#}");
        0
    }) as u32
}

fn indexed_bytes(index: u32, key: Tgi) -> Result<Option<Cow<'static, [u8]>>> {
    let mut index = index as usize;
    if save_resource_scope::contains(&key) {
        if index == 0 {
            return save_resource_scope::with_resource(&key, |data| {
                ensure!(
                    (1..=MAX_XML_BYTES).contains(&data.len()),
                    "unsupported saved XML size"
                );
                Ok(Cow::Owned(data.to_vec()))
            });
        }
        index -= 1;
    }
    if user_outfits::contains(&key) {
        if index == 0 {
            return Ok(user_outfits::data(key).map(|bytes| Cow::Owned(bytes.to_vec())));
        }
        index -= 1;
    }
    let Some(vfs) = resource_packages(key.type_id) else {
        return Ok(None);
    };
    let Some(bytes) = vfs.read_copy(&key, index)? else {
        return Ok(None);
    };
    Ok(Some(bytes).filter(|bytes| script_document_size(bytes.len())))
}

fn nth_xml<R: Default>(index: u32, key: Tgi, read: impl FnOnce(&[u8]) -> Result<R>) -> R {
    match indexed_bytes(index, key).and_then(|bytes| bytes.as_deref().map(read).transpose()) {
        Ok(value) => value.unwrap_or_default(),
        Err(error) => {
            if !matches!(
                error.downcast_ref::<oh_dbpf::DbpfError>(),
                Some(oh_dbpf::DbpfError::NoResourceStream(_))
            ) {
                eprintln!("Cannot read XML copy {index} of {key}: {error:#}");
            }
            R::default()
        }
    }
}

pub(crate) fn nth_document(index: u32, instance: u64, group: u32, type_id: u32) -> *mut c_void {
    let Some(resources) = XML_RESOURCES.get() else {
        return null_mut();
    };
    let key = Tgi {
        type_id,
        group,
        instance,
    };
    nth_xml(index, key, |bytes| {
        Ok(parse_xml(
            resources.parser,
            bytes,
            &format!("{key} copy={index}"),
        ))
    })
}

pub(crate) fn nth_string(index: u32, instance: u64, group: u32, type_id: u32) -> *const u8 {
    nth_xml(
        index,
        Tgi {
            type_id,
            group,
            instance,
        },
        script_text,
    )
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

pub(crate) fn decode_xml_text(bytes: &[u8]) -> Result<Cow<'_, str>> {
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

/// What a script load of `key` reads: the key or its paired key, or nothing
/// for a resource without a stream or of a size the original refuses.
fn read_resource(packages: &Vfs, key: Tgi) -> Result<Option<Cow<'_, [u8]>>> {
    Ok(
        read_entry(packages, packages.find(&key))?
            .filter(|bytes| script_document_size(bytes.len())),
    )
}

/// Reads what a lookup of `key` opens: the key or its paired key, as
/// [`installed_resource_exists`] answers.
fn read_lookup(packages: &Vfs, key: Tgi) -> Result<Option<Cow<'_, [u8]>>> {
    let bytes = read_entry(packages, packages.find(&key))?;
    if let Some(bytes) = &bytes {
        ensure!(
            (1..=MAX_XML_BYTES).contains(&bytes.len()),
            "unsupported XML resource size {}",
            bytes.len()
        );
    }
    Ok(bytes)
}

fn read_entry(packages: &Vfs, entry: Option<oh_vfs::ResourceRef>) -> Result<Option<Cow<'_, [u8]>>> {
    let Some(entry) = entry else {
        return Ok(None);
    };
    let bytes = match packages.read(&entry) {
        Ok(bytes) => bytes,
        Err(error)
            if matches!(
                error.downcast_ref::<oh_dbpf::DbpfError>(),
                Some(oh_dbpf::DbpfError::NoResourceStream(_))
            ) =>
        {
            return Ok(None)
        }
        Err(error) => return Err(error),
    };
    Ok(Some(bytes))
}

/// Reads a bounded resource from the installed archive view used by this boot.
pub(crate) fn installed_bytes(key: Tgi) -> Result<Option<Cow<'static, [u8]>>> {
    let Some(resources) = XML_RESOURCES.get() else {
        return Ok(None);
    };
    read_lookup(&resources.vfs, key)
}

#[cfg(test)]
mod tests {
    use super::{cas_part_load, counted_resource, decode_xml_text, product_flags, switch_value};
    use oh_dbpf::Tgi;
    use oh_formats::types;

    #[test]
    fn dialogs_are_switched_off_only_on_request() {
        let ask = |flag: &str, set: Option<&str>| {
            switch_value(flag, |name| {
                set.filter(|_| name == "OPENHOOD_LIVE_NO_DIALOGS")
                    .map(Into::into)
            })
        };
        assert_eq!(ask("nodialogs", None), None, "a player sees every dialog");
        assert_eq!(ask("nodialogs", Some("0")), None);
        assert_eq!(ask("nodialogs", Some("")), None);
        assert_eq!(ask("noDialogs", Some("1")), Some(vec![u16::from(b'1')]));
        assert_eq!(ask("speed", Some("1")), None, "no other switch changes");
        assert_eq!(ask("worldFile", Some("1")), None);
    }

    #[test]
    fn the_empty_cas_part_key_loads_an_empty_part() {
        assert_eq!(cas_part_load([0; 16]), [0; 72]);
    }

    pub(super) fn casp(applicability: u32, keys: &[Tgi]) -> Vec<u8> {
        let mut data = 18u32.to_le_bytes().to_vec();
        data.extend([0; 4]);
        data.extend(0u32.to_le_bytes()); // No presets.
        data.push(0); // Empty name.
        data.extend(3.5f32.to_le_bytes());
        data.push(0);
        for value in [5, 0x8000_0000, applicability, 0x0004_0001u32] {
            data.extend(value.to_le_bytes());
        }
        data.extend([0, 1, 255, 255, 255, 255]); // Naked, parent, blends.
        data.extend(0u32.to_le_bytes());
        data.extend([0; 7]); // Visual, LODs and texture lists.
        data.push(0); // Empty shoe material.
        let offset = (data.len() - 8) as u32;
        data[4..8].copy_from_slice(&offset.to_le_bytes());
        data.push(keys.len() as u8);
        for key in keys {
            data.extend(key.instance.to_le_bytes());
            data.extend(key.group.to_le_bytes());
            data.extend(key.type_id.to_le_bytes());
        }
        data
    }

    #[test]
    fn cas_parts_carry_the_catalog_fields_in_managed_key_order() {
        let key = Tgi {
            type_id: types::CASP,
            group: 0x0800_0012,
            instance: 0x1122_3344_5566_7788,
        };
        let naked = Tgi {
            instance: 0xA,
            ..key
        };
        let parent = Tgi {
            instance: 0xB,
            ..key
        };
        let record =
            |bytes: &[u8]| super::cas_part_record(key, &oh_formats::casp::parse(bytes).unwrap());
        let part = record(&casp(0x1048, &[naked, parent]));
        assert_eq!(part[..16], super::managed_key_bytes(Some(key)));
        let word = |at: usize| u32::from_le_bytes(part[at..at + 4].try_into().unwrap());
        assert_eq!(word(16), 0x1148, "the human bit fills a missing species");
        assert_eq!(word(20), 5);
        assert_eq!(word(24), 0x0004_0001);
        assert_eq!(f32::from_bits(word(28)), 3.5);
        assert_eq!(part[32..48], super::managed_key_bytes(Some(parent)));
        assert_eq!(part[48..64], super::managed_key_bytes(Some(naked)));
        assert_eq!(part[64..], [0; 8]);
        let pet = record(&casp(0x0400_0248, &[naked, parent]));
        assert_eq!(
            u32::from_le_bytes(pet[16..20].try_into().unwrap()),
            0x0400_0248
        );
    }

    #[test]
    fn sim_outfit_handles_count_and_release_their_parts() {
        let part = Tgi {
            type_id: 0x1234,
            group: 0,
            instance: 1,
        };
        let rig = Tgi {
            type_id: oh_formats::types::RIG,
            group: 0x0403_0201,
            instance: 0x0c0b_0a09_0807_0605,
        };
        let snapshot = crate::outfit_cache::tests::parsed;
        let handle = super::register_sim_outfit(
            snapshot(0x1120, &[part, super::managed_key([0; 16])]),
            Some(rig),
        );
        let pet = super::register_sim_outfit(snapshot(0x6210, &[]), None);
        assert_eq!(
            super::sim_outfit_rig_key(handle),
            [0xde, 0x13, 0xaf, 0x8e, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12]
        );
        assert_eq!(super::sim_outfit_rig_key(pet), [0; 16]);
        assert_eq!(super::sim_outfit_rig_key(handle ^ 0x0100_0000), [0; 16]);
        assert_eq!(super::sim_outfit_age_gender_species(handle), 0x1120);
        assert_eq!(super::sim_outfit_age_gender_species(pet), 0x6210);
        assert_eq!(
            super::sim_outfit_age_gender_species(handle ^ 0x0100_0000),
            0
        );
        super::sim_outfit_free(pet);
        assert_eq!(super::sim_outfit_age_gender_species(pet), 0);
        assert_eq!(super::sim_outfit_age_gender_species(handle), 0x1120);
        assert_eq!(handle >> 24, 0x35);
        assert_eq!(super::sim_outfit_part_count(handle), 2);
        // Neither a non-CASP key nor an empty slot is in the catalog.
        assert_eq!(super::sim_outfit_part(handle, 0), [0; 72]);
        assert_eq!(super::sim_outfit_part(handle, 1), [0; 72]);
        assert_eq!(super::sim_outfit_part(handle, 2), [0; 72]);
        assert_eq!(super::sim_outfit_part_count(handle & 0x00FF_FFFF), 0);
        super::sim_outfit_free(handle);
        assert_eq!(super::sim_outfit_rig_key(handle), [0; 16]);
        assert_eq!(super::sim_outfit_age_gender_species(handle), 0);
        assert_eq!(super::sim_outfit_part_count(handle), 0);
        assert_eq!(super::sim_outfit_load([0; 16]), 0);
    }

    #[test]
    fn a_suppressed_document_has_no_stream_even_when_a_lower_package_has_xml() -> anyhow::Result<()>
    {
        use super::{parse_resource, read_lookup, read_resource};
        use oh_dbpf::PackageWriter;
        use oh_vfs::{Source, Vfs};

        extern "system" fn parsed(_: *const u8, _: usize, _: *const u16) -> *mut std::ffi::c_void {
            std::ptr::NonNull::dangling().as_ptr()
        }

        let temp = tempfile::tempdir()?;
        let key = Tgi {
            type_id: 0x12345678,
            group: 0,
            instance: 10,
        };
        let active = Tgi {
            instance: 12,
            ..key
        };
        let base = temp.path().join("original.package");
        let patch = temp.path().join("patch.package");
        let mut writer = PackageWriter::new();
        writer.add(key, b"<previous/>", false)?;
        writer.add(active, b"<visible/>", false)?;
        // `key` also has a pair, and `paired` lies only under its pair.
        let pair = |key: Tgi| Tgi {
            group: 0x0800_0000,
            ..key
        };
        let paired = Tgi {
            instance: 14,
            ..key
        };
        writer.add(pair(key), b"<pair/>", false)?;
        writer.add(pair(paired), b"<paired/>", false)?;
        std::fs::write(&base, writer.finish()?)?;
        let mut writer = PackageWriter::new();
        writer.add(key, &[0], false)?;
        let mut suppressed = writer.finish()?;
        let size = suppressed.len() - 8;
        suppressed[size..size + 4].copy_from_slice(&u32::MAX.to_le_bytes());
        std::fs::write(&patch, suppressed)?;

        let packages = Vfs::with_cache(
            vec![Source::new(base, 0), Source::new(patch, 1)],
            &temp.path().join("index"),
        )?;
        assert!(packages.get(&key).is_some());
        assert!(read_resource(&packages, key)?.is_none());
        assert!(parse_resource(&packages, parsed, key)?.is_null());
        assert_eq!(
            read_resource(&packages, active)?.as_deref(),
            Some(&b"<visible/>"[..])
        );
        assert!(!parse_resource(&packages, parsed, active)?.is_null());
        // A load follows the lookup to the pair, but an exact record without
        // a stream ends the search.
        assert!(read_resource(&packages, paired)?.is_some());
        assert!(!parse_resource(&packages, parsed, paired)?.is_null());
        assert_eq!(
            read_lookup(&packages, paired)?.as_deref(),
            Some(&b"<paired/>"[..])
        );
        assert!(read_lookup(&packages, key)?.is_none());
        Ok(())
    }

    /// A game, a mod and two files of the store that share the keys of the
    /// scripts: documents, tunings and state graphs.
    #[test]
    fn scripts_read_documents_tunings_and_graphs_from_mods_and_the_store() -> anyhow::Result<()> {
        use super::{counted_resource, from_player, lpstr_resource, read_resource};
        use oh_dbpf::PackageWriter;
        use std::ffi::CStr;
        use std::fs;
        extern "system" {
            fn CoTaskMemFree(block: *mut std::ffi::c_void);
        }

        let temp = tempfile::tempdir()?;
        let game = temp.path().join("game");
        let player = temp.path().join("player");
        let types = [types::XML, types::ITUN, super::GRAPH_TYPE];
        let key = |type_id, instance| Tgi {
            type_id,
            group: 0,
            instance,
        };
        let package = |path: &str, rows: &[(u64, u32)]| -> anyhow::Result<()> {
            let mut writer = PackageWriter::new();
            for type_id in types.into_iter().chain([types::OBJD]) {
                for &(instance, group) in rows {
                    let row = Tgi {
                        group,
                        ..key(type_id, instance)
                    };
                    writer.add(row, path.as_bytes(), false)?;
                }
            }
            let path = temp.path().join(path);
            fs::create_dir_all(path.parent().unwrap())?;
            Ok(fs::write(path, writer.finish()?)?)
        };
        const BASE: &str = "game/GameData/Shared/Packages/DeltaBuild0.package";
        const MOD: &str = "player/Mods/Packages/a.package";
        const STORE: &str = "player/DCCache/dcdb1.dbc";
        package(BASE, &[(1, 0), (2, 0)])?;
        // The rules of the game put its packages above the store.
        let rule = "Priority -799\nPackedFile Packages/*.package\n";
        fs::write(game.join("GameData/Shared/Resource.cfg"), rule)?;
        package(MOD, &[(1, 0), (4, 0x0800_0000)])?;
        package("player/DCCache/dcdb0.dbc", &[(1, 0), (2, 0), (3, 0)])?;
        package(STORE, &[(1, 0), (2, 0), (3, 0)])?;
        let packages =
            super::mount_player_vfs(&game, Some(&player), &temp.path().join("player-index"))?;

        for type_id in types {
            assert!(from_player(type_id), "{type_id:08X} reads the game only");
            // The mod wins, the game beats the store, and what only the store
            // or only the paired group has is found as well.
            for (instance, winner) in [(1, MOD), (2, BASE), (3, STORE), (4, MOD)] {
                let bytes = read_resource(&packages, key(type_id, instance))?;
                assert_eq!(bytes.as_deref(), Some(winner.as_bytes()), "{instance}");
            }
            // One entry for each package, and one for the whole store.
            let count = |instance| counted_resource(&packages, type_id, 0, instance);
            assert_eq!([1, 2, 3, 4, 5].map(count), [3, 2, 1, 0, 0]);
            for (index, source) in [MOD, BASE, STORE].into_iter().enumerate() {
                let bytes = packages.read_copy(&key(type_id, 1), index)?;
                assert_eq!(bytes.as_deref(), Some(source.as_bytes()), "copy {index}");
            }
            assert!(packages.read_copy(&key(type_id, 1), 3)?.is_none());
        }
        // The lists of the catalog are a separate decision.
        assert!(!from_player(types::OBJD));

        // The text of any type is returned, not of documents alone.
        let text = lpstr_resource(&packages, key(types::ITUN, 1))?;
        // SAFETY: the call returned an owned string with a terminator.
        unsafe {
            assert_eq!(CStr::from_ptr(text.cast()).to_str()?, MOD);
            CoTaskMemFree(text.cast_mut().cast());
        }
        Ok(())
    }

    #[test]
    fn a_damaged_mod_file_gives_no_document_and_hides_nothing_else() -> anyhow::Result<()> {
        use super::{parse_resource, script_document_size};
        use oh_dbpf::PackageWriter;
        use std::fs;
        extern "system" fn parsed(_: *const u8, _: usize, _: *const u16) -> *mut std::ffi::c_void {
            std::ptr::NonNull::dangling().as_ptr()
        }

        let temp = tempfile::tempdir()?;
        let game = temp.path().join("game");
        let mods = temp.path().join("player/Mods/Packages");
        fs::create_dir_all(game.join("GameData"))?;
        fs::create_dir_all(&mods)?;
        let key = |instance| Tgi {
            type_id: types::XML,
            group: 0,
            instance,
        };
        let mut writer = PackageWriter::new();
        writer.add(key(1), b"<good/>", false)?;
        writer.add(key(2), b"", false)?;
        writer.add(key(3), &vec![b' '; 2_048_001], false)?;
        fs::write(mods.join("b.package"), writer.finish()?)?;
        fs::write(mods.join("a.package"), b"not a package")?;
        let packages = super::mount_player_vfs(
            &game,
            Some(&temp.path().join("player")),
            &temp.path().join("index"),
        )?;
        assert!(!parse_resource(&packages, parsed, key(1))?.is_null());
        assert!(parse_resource(&packages, parsed, key(2))?.is_null());
        assert!(parse_resource(&packages, parsed, key(3))?.is_null());
        assert_eq!(
            [0, 1, 2_048_000, 2_048_001].map(script_document_size),
            [false, true, true, false]
        );
        Ok(())
    }

    /// The replaced tunings and tables of the player's mods reach the scripts.
    /// Prints only keys and counts.
    #[test]
    #[ignore = "requires OPENHOOD_GAME_DIR, OPENHOOD_USER_DIR and OPENHOOD_BOOT_SCRATCH"]
    fn installed_scripts_read_the_mods() -> anyhow::Result<()> {
        use super::{find_installed_resource, keys_of_type, player_vfs, resource_exists_by_key};
        super::configure_for_tests()?;
        let player = player_vfs()?;
        let game = &super::XML_RESOURCES.get().unwrap().vfs;
        let mut read = 0;
        for type_id in [types::XML, types::ITUN, super::GRAPH_TYPE] {
            let keys: std::collections::HashSet<_> = keys_of_type(type_id).into_iter().collect();
            let (mut replaced, mut changed, mut added) = (0, 0, 0);
            for row in player.iter_type(type_id) {
                let key = row.tgi();
                assert!(keys.contains(&key), "{key} is not listed");
                assert!(resource_exists_by_key(&key), "{key} does not exist");
                let from = player.source(&row).unwrap().1;
                let old = game.get(&key);
                if old.is_some() && from != "Mods" {
                    continue;
                }
                let bytes = player.read(&row)?;
                assert_eq!(
                    find_installed_resource(key)?.as_deref(),
                    Some(&*bytes),
                    "{key}"
                );
                read += 1;
                let Some(old) = old else {
                    added += 1;
                    continue;
                };
                replaced += 1;
                if game.read(&old)? != bytes {
                    changed += 1;
                    println!("CHANGED {key}");
                }
            }
            println!(
                "SCRIPTS {type_id:08X}: replaced {replaced}, other bytes {changed}, added {added}"
            );
        }
        anyhow::ensure!(read > 0, "the profile has no mods and no store");
        Ok(())
    }

    /// Mods open objects whose names only the store has.
    #[test]
    #[ignore = "requires the installed game and the packages of the player"]
    fn installed_names_come_from_the_mods_and_the_store_too() -> anyhow::Result<()> {
        use crate::name_guid_lookup::NameGuidLookup;
        super::configure_for_tests()?;
        let player = super::player_vfs()?;
        let game = NameGuidLookup::read(&super::XML_RESOURCES.get().unwrap().vfs)?;
        let (mut added, mut changed) = (0, 0);
        for (hash, guid) in NameGuidLookup::read(player)?.rows() {
            assert_eq!(super::guid_by_name_hash(hash), guid);
            match game.by_hash(hash) {
                0 => added += 1,
                old if old != guid => {
                    changed += 1;
                    println!("CHANGED {hash:016X} {old:X} {guid:X}");
                }
                _ => {}
            }
        }
        println!("NAMES added {added}, changed {changed}");
        for name in [
            "widgetRobot",
            "widgetFishTank",
            "SculptureFloorOctopus",
            "SculptureFloorGryphon",
            "petHouseCheapEP5",
            "petBedLargeCanopyEP5",
            "kittyBagTurtleShellEP5",
            "scratchingPostPalmTreeEP5",
        ] {
            assert_ne!(super::guid_by_name(Some(name)), 0, "{name}");
        }
        Ok(())
    }

    /// Time of a start with and without the packages of the player.
    #[test]
    #[ignore = "requires the installed game and the packages of the player"]
    fn installed_mounts_are_measured() -> anyhow::Result<()> {
        let game = super::configured_path("OPENHOOD_GAME_DIR")?;
        let temp = tempfile::tempdir()?;
        for (name, user) in [("game", false), ("player", true)] {
            for run in ["build", "cached", "cached"] {
                let start = std::time::Instant::now();
                let install = if user {
                    oh_vfs::GameInstall::discover_with_user_content(&game, None)?
                } else {
                    oh_vfs::GameInstall::discover(&game)?
                };
                let found = start.elapsed();
                let vfs =
                    oh_vfs::Vfs::with_cache(install.sources().to_vec(), &temp.path().join(name))?;
                println!(
                    "MOUNT {name} {run}: {:?}, of it the search {found:?}, {} keys",
                    start.elapsed(),
                    vfs.len()
                );
                assert_eq!(vfs.cache_hit(), run == "cached");
            }
        }
        Ok(())
    }

    #[test]
    fn player_mod_can_restore_a_suppressed_audio_event() -> anyhow::Result<()> {
        use oh_dbpf::PackageWriter;
        use std::fs;

        let temp = tempfile::tempdir()?;
        let game = temp.path().join("game");
        let data = game.join("GameData");
        let player = temp.path().join("player");
        let overrides = player.join("Mods/Overrides");
        fs::create_dir_all(&data)?;
        fs::create_dir_all(&overrides)?;
        let cache = temp.path().join("index");
        let name = "test_water_loop";
        let event = oh_formats::audio_tuning::event_key(name);
        let mut writer = PackageWriter::new();
        writer.add(event, &[0], false)?;
        let mut masked = writer.finish()?;
        // One DBPF row ends with the expanded size and compression words.
        let size = masked.len() - 8;
        masked[size..size + 4].copy_from_slice(&u32::MAX.to_le_bytes());
        fs::write(data.join("DeltaBuild1.package"), masked)?;

        let base = super::mount_player_vfs(&game, Some(&player), &cache)?;
        assert!(super::deleted_audio_stream(&base, name)?);
        drop(base);

        let mut writer = PackageWriter::new();
        writer.add(event, &0u32.to_be_bytes(), false)?;
        fs::write(overrides.join("restored.package"), writer.finish()?)?;
        let mounted = super::mount_player_vfs(&game, Some(&player), &cache)?;
        assert!(!super::deleted_audio_stream(&mounted, name)?);
        assert_eq!(
            mounted.source(&mounted.get(&event).unwrap()).unwrap().1,
            "Mods"
        );
        Ok(())
    }

    #[test]
    fn color_info_copies_the_exact_saved_stream_into_an_owned_byte_array() -> anyhow::Result<()> {
        use crate::native::safearray;
        use oh_dbpf::{Package, PackageWriter};
        use std::sync::Arc;
        extern "system" {
            fn CoTaskMemFree(block: *mut std::ffi::c_void);
        }

        let _serial = crate::saved_native_reader::TEST_WORLD
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let key = Tgi {
            type_id: 0x8888_7777,
            group: 0xabcd_1234,
            instance: 0x9876_5432_10fe_dcba,
        };
        let bytes = [0, 0xff, 0x81, 0, 9];
        let mut writer = PackageWriter::new();
        writer.add(Tgi { group: 0, ..key }, b"other group", false)?;
        writer.add(key, &bytes, true)?;
        let package = Arc::new(Package::from_bytes(writer.finish()?)?);
        let world = crate::save_resource_scope::mount_saved_world(package, None, None)?;
        let block = super::color_info(super::managed_key_bytes(Some(key)));
        let raw = super::raw_color_info(super::managed_key_bytes(Some(key)));
        drop(world);
        assert!(!block.is_null());
        assert!(!raw.is_null());
        // SAFETY: only the test owns the newly returned array, which is
        // independent of the DBPF mapping that has just been released.
        let copy = unsafe { safearray::read::<u8>(raw) };
        unsafe { safearray::destroy(raw) };
        assert_eq!(copy, Some(Some(bytes.to_vec())));
        let empty = super::counted_bytes(&[])?;
        // Both calls transfer ownership of one allocation, independent of the mount.
        unsafe {
            assert_eq!(block.cast::<i32>().read(), bytes.len() as i32);
            assert_eq!(block.cast::<i32>().add(1).cast::<[u8; 5]>().read(), bytes);
            assert_eq!(empty.cast::<i32>().read(), 0);
            CoTaskMemFree(block);
            CoTaskMemFree(empty);
        }
        Ok(())
    }

    /// The table of a town's residents. A town without one keeps its families;
    /// with the table of another town the scripts take every family away.
    #[test]
    fn a_document_of_the_played_world_is_read_from_it() -> anyhow::Result<()> {
        use oh_dbpf::{Package, PackageWriter};
        use std::{ffi::CStr, sync::Arc};
        extern "system" {
            fn CoTaskMemFree(block: *mut std::ffi::c_void);
        }

        let _serial = crate::saved_native_reader::TEST_WORLD
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let key = Tgi {
            type_id: types::XML,
            group: 0,
            instance: 0x9876_5432_10fe_dcba,
        };
        assert!(!super::resource_exists_by_key(&key));
        let mut writer = PackageWriter::new();
        writer.add(key, b"<Town/>", true)?;
        let package = Arc::new(Package::from_bytes(writer.finish()?)?);
        let world = crate::save_resource_scope::mount_saved_world(package, None, None)?;
        assert!(super::resource_exists_by_key(&key));
        assert_eq!(super::count_resources(key.instance, 0, types::XML), 1);
        assert_eq!(
            super::indexed_bytes(0, key)?.as_deref(),
            Some(&b"<Town/>"[..])
        );
        assert!(super::keys_of_type(types::XML).contains(&key));
        let text = super::document_text(key)?;
        drop(world);
        // SAFETY: the call returned an owned string with a terminator.
        unsafe {
            assert_eq!(CStr::from_ptr(text.cast()).to_str()?, "<Town/>");
            CoTaskMemFree(text.cast_mut().cast());
        }
        assert!(!super::resource_exists_by_key(&key));
        Ok(())
    }

    #[test]
    fn simulator_compares_instance_words_and_keeps_unreadable_slots() {
        let key = |instance, group| Tgi {
            instance,
            group,
            type_id: types::OBJK,
        };
        let low = key(2, 0);
        let high = key(0x1_0000_0001, 4);
        let other = key(high.instance, 3);
        let values = super::simulation_words(vec![low, high, other, low], |k| k != high);
        assert_eq!(values, [1, 1, 0, 0, 2, 0]);
        let array = crate::native::safearray::allocate_pairs(&values).unwrap();
        // SAFETY: the caller owns this array through the read and releases it once.
        unsafe {
            assert_eq!(
                crate::native::safearray::read::<u64>(array),
                Some(Some(vec![other.instance, 0, low.instance])),
            );
            crate::native::safearray::destroy(array);
        }
    }

    #[test]
    fn counted_resources_report_the_installed_key() -> anyhow::Result<()> {
        use oh_dbpf::PackageWriter;
        use std::fs;

        let temp = tempfile::tempdir()?;
        let data = temp.path().join("game/GameData");
        fs::create_dir_all(&data)?;
        let key = oh_dbpf::Tgi {
            type_id: 0x1a32_01cd,
            group: 0,
            instance: 7,
        };
        let mut writer = PackageWriter::new();
        writer.add(key, b"<a/>", false)?;
        fs::write(data.join("DeltaBuild0.package"), writer.finish()?)?;
        let vfs =
            super::mount_player_vfs(&temp.path().join("game"), None, &temp.path().join("index"))?;
        assert_eq!(counted_resource(&vfs, key.type_id, 0, 7), 1);
        assert_eq!(counted_resource(&vfs, key.type_id, 0, 8), 0);
        Ok(())
    }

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

    #[test]
    fn an_absent_outfit_is_retried_once_with_the_folded_group() {
        let key = |group| Tgi {
            type_id: types::SIMO,
            group,
            instance: 7,
        };
        let present = |found: &'static [u32]| move |key: Tgi| Ok(found.contains(&key.group));
        let find = |group, found| super::find_outfit_in(key(group), present(found)).unwrap();
        assert_eq!(find(0x0200_0001, &[0x0200_0001]), Some(key(0x0200_0001)));
        assert_eq!(find(0x0200_0001, &[0x0000_0003]), Some(key(0x0000_0003)));
        assert_eq!(find(0x0200_0001, &[]), None);
        assert_eq!(find(0, &[]), None);
        let failing = |_: Tgi| anyhow::bail!("unreadable source");
        assert!(super::find_outfit_in(key(1), failing).is_err());
    }
}
