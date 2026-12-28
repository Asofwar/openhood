//! Native UI thumbnail requests. See the thumbnail section of docs/scriptcore/UIManager.md.

use std::collections::BTreeMap;
use std::sync::{Arc, LazyLock, Mutex, OnceLock};

use anyhow::Result;
use oh_dbpf::Tgi;
use oh_formats::{audio_tuning::name_hash, objd, sim_presets, types};

use super::{lock, ImageObject, WindowRegistry, WINDOWS};
use crate::household_thumbnails::FIRST_IMAGE;
use crate::parallel::{TickJobs, Ticket, WorkerPool};
use crate::saved_native_reader::component_queries::{thumbnail_template, ThumbnailTemplate};
use crate::ui_image_frame::{UiImageV1, PRIVATE_THUMBNAIL};
use crate::{resources, save_resource_scope};

mod ui;

const SIZES: Tgi = Tgi {
    type_id: 0x1f88_6ead,
    group: 0,
    instance: 0x03f6_2529_d665_a8df,
};

const DEFAULT: u32 = 0x4f52_2b1a;
const SIM: u32 = 0x8a5b_4bec;
const OBJECT: u32 = 0x5a2d_d454;
const CUSTOM: u32 = 0x2e75_c764;

#[derive(Default)]
struct Sizes(BTreeMap<u32, [Option<[u32; 2]>; 4]>);

impl Sizes {
    /// The installed INI contains one pair of dimensions per named size.
    fn parse(data: &[u8]) -> Option<Self> {
        let mut sizes = Self::default();
        let mut section = None;
        for line in std::str::from_utf8(data)
            .ok()?
            .trim_start_matches('\u{feff}')
            .lines()
        {
            let line = line.split(';').next()?.trim();
            if let Some(name) = line.strip_prefix('[') {
                section = Some(name_hash(name.strip_suffix(']')?.trim()));
                continue;
            }
            let Some((property, value)) = line.split_once('=') else {
                continue;
            };
            let Some(index) = ["small", "medium", "large", "xlarge"]
                .iter()
                .position(|name| name.eq_ignore_ascii_case(property.trim()))
            else {
                continue;
            };
            let (width, height) = value
                .trim()
                .strip_prefix('(')?
                .strip_suffix(')')?
                .split_once(',')?;
            let pair = [width.trim().parse().ok()?, height.trim().parse().ok()?];
            if pair.contains(&0) {
                return None;
            }
            sizes.0.entry(section?).or_default()[index] = Some(pair);
        }
        Some(sizes)
    }

    fn installed() -> Option<&'static Self> {
        static TABLE: OnceLock<Sizes> = OnceLock::new();
        if let Some(table) = TABLE.get() {
            return Some(table);
        }
        // Do not memoize missing data before the archive view has been published.
        let sizes = if resources::installed_resource_exists(&SIZES)? {
            Self::parse(&resources::installed_bytes(SIZES).ok()??)?
        } else {
            Self::default()
        };
        Some(TABLE.get_or_init(|| sizes))
    }

    fn extent(&self, key: Tgi, size: usize) -> [u32; 2] {
        let section = match key.type_id & !3 {
            0x0580_a2cc | 0x5437_2470 => SIM,
            0x0580_a2b4 | 0x2653_e3c8 | 0x5de9_dba0 | 0x2d42_84f0 => OBJECT,
            0x0589_dc44 => 0x6143_7143,
            0x05b1_7698 | 0x05b1_b524 => OBJECT,
            0x7aed_2fc0 => 0x7a28_a359,
            0xad36_6f94 => 0x703e_7dae,
            0x626f_60cc => 0x6283_ae8a,
            0xd84e_7fc4 | 0xf6a0_b710 => 0x8c8a_aca8,
            FIRST_IMAGE | 0x9a6b_ff0c => 0xae0b_beee,
            0x56fe_4680 => 0x9a3a_ee83,
            0x4638_d6d0 => 0x37bf_840d,
            0x85aa_4520 => 0xd510_1efc,
            0x0e99_21f0 => 0x0e98_d566,
            0x7461_adb0 => 0x6912_f019,
            0x0cc0_ec90 => return [200; 2],
            0xdc0_fb990 => return [64 << size; 2],
            _ => DEFAULT,
        };
        self.0
            .get(&section)
            .and_then(|row| row[size])
            .or_else(|| self.0.get(&DEFAULT).and_then(|row| row[size]))
            .unwrap_or([[32; 2], [64; 2], [128; 2], [512; 2]][size])
            .map(|n| n.min(512))
    }
}

#[derive(Debug, PartialEq)]
pub(super) struct Request {
    pub(super) source: Tgi,
    pub(super) template: u64,
    pub(super) index: i32,
    pub(super) age_gender: u32,
    pub(super) size: u32,
    pub(super) live_update: bool,
    pub(super) camera: i32,
    pub(super) technique: i32,
    pub(super) geometry: u32,
    pub(super) material: u32,
    pub(super) placeholder: u32,
    do_not_cache: bool,
    additional_sizes: u32,
}

#[cfg(native_stubs)]
pub(crate) fn portrait_target(
    source: Tgi,
    index: i32,
    size: u32,
    camera: i32,
    technique: i32,
    template: u64,
) -> Option<(Tgi, [u32; 2])> {
    let key = make_key(source, index, size, camera, technique, template, None)?;
    Some((key, Sizes::installed()?.extent(key, size as usize)))
}

#[cfg(native_stubs)]
pub(crate) fn pregeneration_target(
    source: Tgi,
    index: i32,
    size: u32,
    camera: i32,
    replacement: Option<u64>,
) -> Option<(Tgi, [u32; 2])> {
    let key = make_key(source, index, size, camera, 0, 0, replacement)?;
    Some((key, Sizes::installed()?.extent(key, size as usize)))
}

pub(crate) fn database_key(
    source: Tgi,
    index: i32,
    size: i32,
    camera: i32,
    technique: i32,
) -> Option<Tgi> {
    let replacement = if source.type_id == types::OBJD {
        let catalog = Tgi {
            group: source.group & 0xff00_0000,
            ..source
        };
        with_bytes(catalog, |bytes| Ok(objd::thumbnail_instance(bytes)?))
            .ok()
            .flatten()
            .flatten()
    } else {
        None
    };
    make_key(
        source,
        index,
        size.try_into().ok()?,
        camera,
        technique,
        0,
        replacement,
    )
}

fn make_key(
    source: Tgi,
    index: i32,
    size: u32,
    camera: i32,
    technique: i32,
    template: u64,
    replacement: Option<u64>,
) -> Option<Tgi> {
    if size > 3 {
        return None;
    }
    Request {
        source,
        template,
        index,
        age_gender: 0,
        size,
        live_update: false,
        camera,
        technique,
        geometry: 0,
        material: 0,
        placeholder: 0,
        do_not_cache: false,
        additional_sizes: 0,
    }
    .key(size, replacement)
}

pub(crate) fn image_exists(key: Tgi) -> bool {
    matches!(key.type_id & !3, 0x0cc0_ec90 | 0xdc0_fb990)
        || with_bytes(key, |_| Ok(())).is_ok_and(|v| v.is_some())
}

pub(crate) fn packed_image(key: Tgi) -> Option<Vec<u8>> {
    with_bytes(key, |data| Ok(data.to_vec())).ok().flatten()
}

impl Request {
    #[cfg(test)]
    pub(super) fn outfit(source: Tgi, index: i32) -> Self {
        Self {
            source,
            template: 0,
            index,
            age_gender: 0x2020,
            size: 2,
            live_update: false,
            camera: 0,
            technique: 0,
            // Every ThumbnailKey of an outfit carries this state.
            geometry: 3_787_619_543,
            material: 0,
            placeholder: 0,
            do_not_cache: false,
            additional_sizes: 0,
        }
    }

    fn resolve(&mut self, template: ThumbnailTemplate) -> bool {
        let source = match template {
            ThumbnailTemplate::Direct => return true,
            ThumbnailTemplate::Missing => return false,
            ThumbnailTemplate::Sim(outfit) => outfit,
            ThumbnailTemplate::Object(catalog) => {
                self.template = 0;
                catalog
            }
        };
        self.source = source.unwrap_or(Tgi {
            type_id: 0,
            group: 0,
            instance: 0,
        });
        true
    }

    /// Convert a description key to the stored image key. An unsupported
    /// description stays visible to the bridge's unimplemented-call report.
    fn key(&self, size: u32, replacement: Option<u64>) -> Option<Tgi> {
        let mut key = self.source;
        let camera = (self.camera as u32) << 20;
        let mut group = 0;
        key.type_id = match key.type_id {
            types::SIMO => {
                let pose = match self.index {
                    0..=255 => self.index as u32,
                    256..=768 if self.template == 0 => 256,
                    _ => 0,
                };
                group = camera | (u32::from(self.technique as u8) << 16) | pose;
                0x0580_a2cc + size
            }
            types::OBJD => {
                if let Some(instance) = replacement {
                    key.instance = instance;
                    key.group &= 0xff00_0000;
                    CUSTOM + size
                } else {
                    0x0580_a2b4 + size
                }
            }
            objd::build::FENCE => 0x2653_e3c8 + size,
            types::STAIR_STYLE => 0x5de9_dba0 + size,
            types::RAILING_STYLE => 0x2d42_84f0 + size,
            oh_formats::catalog_wall::FINISH_TYPE => 0x0589_dc44 + size,
            oh_formats::catalog_foundation::TYPE => types::IMAG_PNG,
            types::MODL if key.group == 0x02c3_bdf7 => 0x7aed_2fc0 + size,
            types::MODL => {
                let state = self
                    .material
                    .to_le_bytes()
                    .into_iter()
                    .fold(self.geometry, |hash, byte| {
                        hash.wrapping_mul(0x0100_0193) ^ u32::from(byte)
                    });
                key.instance = u64::from(key.instance as u32) | (u64::from(state) << 32);
                0xad36_6f94 + size
            }
            objd::build::FIREPLACE => 0x05b1_7698 + size,
            objd::build::PAINT => 0x05b1_b524 + size,
            types::CASP | types::COMPOUND_BLEND | types::FUR_BLEND => {
                group = self.index.max(0) as u32;
                0x626f_60cc + size
            }
            types::HAIR_TONE | types::FACE | types::SKIN_TONE_PRESET => 0x626f_60cc + size,
            0x04f8_8964 => {
                group = camera;
                0x5437_2470 + size.min(2)
            }
            0xdea2_951c => {
                group = camera | self.index as u32;
                0x0580_a2cc + size
            }
            0x0b3a_415e => FIRST_IMAGE + size,
            types::DDS => match key.group {
                0x0272_2299 => 0x4638_d6d0 + size,
                0x0276_a838 | 0x02bd_69a0 => 0x56fe_4680 + size,
                0x024b_9fca => 0x85aa_4520 + size,
                0x0e99_28a8 => 0x0e99_21f0 + size,
                0x0233_c64c => 0x7461_adb0 + size,
                _ => return None,
            },
            0x0276_a838 | 0x02bd_69a0 => 0x56fe_4680 + size,
            0x436f_ee4c => 0xd84e_7fc4 + size,
            0x9a6b_ff0c | 0xf6a0_b710 | CUSTOM => key.type_id + size,
            0x0cc0_ec90 | 0xdc0_fb990 => key.type_id,
            0 | types::IMAG_PNG => types::IMAG_PNG,
            _ => return None,
        };
        if group != 0 {
            key.group = group | (key.group & 0xf800_0000);
        }
        Some(key)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(super) enum State {
    Pending,
    Packed(Arc<[u8]>),
    NeedsRender,
    Failed,
}

#[derive(Debug, PartialEq)]
pub(super) struct Variant {
    pub(super) key: Tgi,
    pub(super) extent: [u32; 2],
    pub(super) texture: [u32; 2],
    pub(super) cache: bool,
    pub(super) state: State,
}

#[derive(Debug, PartialEq)]
pub(super) struct Thumbnail {
    pub(super) owner: u32,
    pub(super) request: Request,
    pub(super) variants: Vec<Variant>,
}

impl Thumbnail {
    pub(super) fn describe(&self, layer: &mut UiImageV1) {
        let request = &self.request;
        let primary = &self.variants[0];
        if !primary.cache {
            layer.flags |= PRIVATE_THUMBNAIL;
        }
        layer.thumbnail_state = match primary.state {
            State::Pending => 1,
            State::Packed(_) => 2,
            State::NeedsRender => 3,
            State::Failed => 4,
        };
        layer.world = self.owner;
        layer.source = request.source.into();
        layer.template = request.template;
        layer.pose = request.index;
        layer.camera = request.camera;
        layer.technique = request.technique;
        layer.age_gender = request.age_gender;
        layer.geometry = request.geometry;
        layer.material = request.material;
        layer.live_update = u32::from(request.live_update);
        layer.extent = primary.extent;
        layer.texture = primary.texture;
    }

    fn new(owner: u32, request: Request, sizes: &Sizes, replacement: Option<u64>) -> Option<Self> {
        Self::with_keys(owner, request, sizes, |request, size| {
            request.key(size, replacement)
        })
    }

    fn with_keys(
        owner: u32,
        request: Request,
        sizes: &Sizes,
        resolve: impl Fn(&Request, u32) -> Option<Tgi>,
    ) -> Option<Self> {
        if request.size > 3 {
            return None;
        }
        let mut variants = Vec::new();
        let extra = (0..4).filter(|size| request.additional_sizes & (1 << size) != 0);
        for size in std::iter::once(request.size).chain(extra) {
            let key = resolve(&request, size)?;
            let extent = sizes.extent(key, size as usize);
            variants.push(Variant {
                key,
                extent,
                texture: extent.map(u32::next_power_of_two),
                cache: !variants.is_empty() || !request.do_not_cache,
                state: State::Pending,
            });
        }
        Some(Self {
            owner,
            request,
            variants,
        })
    }
}

/// Read from the mounted world first (including its retained Sim outfits),
/// then from the same installation archive view used by the UI. The library
/// comes last: an export gives its content a new number, and only the new
/// package holds the picture under it.
pub(super) fn with_bytes<T>(key: Tgi, read: impl Fn(&[u8]) -> Result<T>) -> Result<Option<T>> {
    if let Some(value) = mounted_bytes(key, &read)? {
        return Ok(Some(value));
    }
    #[cfg(native_stubs)]
    if let Some(bytes) = crate::download_content::export_bin::picture(key) {
        return read(&bytes).map(Some);
    }
    Ok(None)
}

fn mounted_bytes<T>(key: Tgi, read: impl Fn(&[u8]) -> Result<T>) -> Result<Option<T>> {
    if save_resource_scope::household_image_evicted(key) {
        return Ok(None);
    }
    if let Some(value) = save_resource_scope::with_resource(&key, &read)? {
        return Ok(Some(value));
    }
    if key.type_id == super::BUILT_IMAGE_TYPE {
        if let Some(data) = crate::download_content::featured::thumbnail(key)? {
            return read(&data).map(Some);
        }
    }
    #[cfg(native_stubs)]
    if let Some(bytes) = crate::thumbnail_manager::pregeneration::packed(key) {
        return read(&bytes).map(Some);
    }
    if key.type_id & !3 == 0x5437_2470 {
        if let Some(data) = crate::download_content::travel::read_sim(&key) {
            return read(&data).map(Some);
        }
    }
    #[cfg(native_stubs)]
    if matches!(key.type_id, types::SIMO | 0x0580_a2cc..=0x0580_a2cf) {
        if let Some(data) = crate::download_content::source::saved_resource(key) {
            return read(&data).map(Some);
        }
    }
    resources::installed_bytes(key)?
        .map(|bytes| read(&bytes))
        .transpose()
}

fn outfit_flags(bytes: &[u8]) -> Result<u32> {
    Ok(sim_presets::parse_simo(bytes)?
        .appearance
        .age_gender_species())
}

type Bytes = Result<Option<Arc<[u8]>>>;
type Slot = (u32, usize);

enum Completion {
    Image(Bytes),
    Invalidated,
}

fn load(owner: u32, key: Tgi) -> Bytes {
    anyhow::ensure!(
        thumbnail_template(0).is_some_and(|(current, _)| current == owner),
        "thumbnail world expired"
    );
    with_bytes(key, |bytes| Ok(Arc::from(bytes)))
}

/// Jobs never hold the window lock during package IO. A ticket may supply
/// several images, but each script receives a distinct UI object.
struct Queue {
    tick: u64,
    jobs: TickJobs<Completion>,
    invalidations: Vec<Ticket>,
    shared: BTreeMap<(u32, Tgi), Ticket>,
    destinations: BTreeMap<Ticket, Vec<Slot>>,
}

impl Queue {
    fn new() -> Self {
        Self {
            tick: 0,
            jobs: TickJobs::new(Arc::new(WorkerPool::new(0))),
            invalidations: Vec::new(),
            shared: BTreeMap::new(),
            destinations: BTreeMap::new(),
        }
    }

    fn submit(&mut self, handle: u32, image: &Thumbnail, read: fn(u32, Tgi) -> Bytes) {
        let owner = image.owner;
        for (index, variant) in image.variants.iter().enumerate() {
            let key = variant.key;
            let existing = self.shared.get(&(owner, key)).filter(|_| variant.cache);
            let ticket = if let Some(ticket) = existing {
                *ticket
            } else {
                let ticket = self
                    .jobs
                    .submit(self.tick, 1, move || Completion::Image(read(owner, key)));
                if variant.cache {
                    self.shared.insert((owner, key), ticket);
                }
                ticket
            };
            self.destinations
                .entry(ticket)
                .or_default()
                .push((handle, index));
        }
    }

    fn invalidate(&mut self, owner: u32, package: Arc<oh_dbpf::Package>, keys: Vec<Tgi>) {
        self.invalidate_variants(owner, package, keys, false);
    }

    fn invalidate_variants(
        &mut self,
        owner: u32,
        package: Arc<oh_dbpf::Package>,
        keys: Vec<Tgi>,
        expire: bool,
    ) {
        for &key in &keys {
            self.shared.remove(&(owner, key));
        }
        // Sequential jobs run at drain in ticket order. Reads submitted after
        // this command must not reuse the result of a read submitted before it.
        let ticket = self.jobs.submit(self.tick, 1, move || {
            if thumbnail_template(0).is_some_and(|(current, _)| current == owner) {
                save_resource_scope::invalidate_images(&package, &keys, expire);
            }
            Completion::Invalidated
        });
        self.invalidations.push(ticket);
    }

    fn cancel_invalidations(&mut self) {
        for ticket in self.invalidations.drain(..) {
            self.jobs.cancel(ticket);
        }
    }

    fn drain(&mut self) -> Vec<(Vec<Slot>, State)> {
        self.tick = self.tick.saturating_add(1);
        self.shared.clear();
        self.invalidations.clear();
        self.jobs
            .drain_due(self.tick)
            .into_iter()
            .filter_map(|(ticket, result)| {
                let state = match result {
                    Ok(Completion::Invalidated) => return None,
                    Ok(Completion::Image(Ok(Some(bytes)))) => State::Packed(bytes),
                    Ok(Completion::Image(Ok(None))) => State::NeedsRender,
                    Ok(Completion::Image(Err(_))) | Err(_) => State::Failed,
                };
                Some((self.destinations.remove(&ticket)?, state))
            })
            .collect()
    }
}

static QUEUE: LazyLock<Mutex<Queue>> = LazyLock::new(|| Mutex::new(Queue::new()));

fn queue() -> std::sync::MutexGuard<'static, Queue> {
    QUEUE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

pub(crate) fn invalidate_household_images(keys: Vec<Tgi>) {
    invalidate_images(keys, false);
}

pub(crate) fn invalidate_images(keys: Vec<Tgi>, expire: bool) {
    if keys.is_empty() {
        return;
    }
    if let (Some((owner, _)), Ok(Some(package))) =
        (thumbnail_template(0), save_resource_scope::active_package())
    {
        if expire {
            queue().invalidate_variants(owner, package, keys, true)
        } else {
            queue().invalidate(owner, package, keys)
        }
    }
}

pub(crate) fn cancel_household_invalidations() {
    queue().cancel_invalidations();
}

impl WindowRegistry {
    fn register_thumbnail(&mut self, mut image: Thumbnail) -> Option<u32> {
        // An image that got no picture stands for its own placeholder.
        while let Some(ImageObject::Thumbnail(old)) = self
            .images
            .get(&image.request.placeholder)
            .map(|old| &old.source)
        {
            if old.variants[0].state != State::Failed || old.request.placeholder == 0 {
                break;
            }
            image.request.placeholder = old.request.placeholder;
        }
        let placeholder = image.request.placeholder;
        if placeholder != 0 {
            if matches!(
                self.images.get(&placeholder).map(|image| &image.source),
                None | Some(ImageObject::HitMask(_))
            ) {
                image.request.placeholder = 0;
            } else {
                self.retain_image(placeholder)?;
            }
        }
        let retained = image.request.placeholder;
        let handle = self.register_image(ImageObject::Thumbnail(Box::new(image)));
        if handle.is_none() && retained != 0 {
            self.release_image(retained);
        }
        handle
    }

    fn publish_thumbnails(&mut self, completed: Vec<(Vec<Slot>, State)>) {
        for (targets, state) in completed {
            for (handle, index) in targets {
                // The script can release an image while the read is pending.
                let Some(ImageObject::Thumbnail(image)) =
                    self.images.get_mut(&handle).map(|v| &mut v.source)
                else {
                    continue;
                };
                image.variants[index].state = state.clone();
                // An image with a picture of its own lets the older one go.
                if index == 0 && matches!(state, State::Packed(_)) {
                    let old = std::mem::take(&mut image.request.placeholder);
                    self.release_image(old);
                }
            }
        }
    }
}

/// Hands over a picture that was taken after its read had completed.
pub(super) fn finish(targets: Vec<(u32, usize)>, state: State) {
    lock(&WINDOWS).publish_thumbnails(vec![(targets, state)]);
}

pub(crate) fn process_thumbnails() {
    let mut completed = queue().drain();
    completed.retain(|(targets, state)| {
        if matches!(state, State::NeedsRender) {
            if super::image_services::request_cas(targets) {
                return false;
            }
            if !super::image_services::request_product(targets) {
                super::image_services::request_outfit(targets);
            }
        }
        true
    });
    if !completed.is_empty() {
        lock(&WINDOWS).publish_thumbnails(completed);
    }
    super::image_services::draw_cas();
    super::image_services::draw_product();
}

/// Native ABI order, including both single-byte booleans and the managed key.
#[allow(clippy::too_many_arguments)]
pub(crate) fn thumbnail_image(
    key: [u8; 16],
    template: u64,
    index: i32,
    age_gender: u32,
    size: i32,
    live_update: bool,
    camera: i32,
    technique: i32,
    geometry: u32,
    material: u32,
    placeholder: u32,
    do_not_cache: bool,
    additional_sizes: u32,
) -> Option<u32> {
    // The primary size indexes a four-element table. Reject invalid enum
    // values before converting them to an index or consulting the archives.
    if !(0..=3).contains(&size) || !crate::thumbnail_manager::is_active() {
        return Some(0);
    }
    let Some(thumbnail) = ui::prepare(Request {
        source: resources::managed_key(key),
        template,
        index,
        age_gender,
        size: size as u32,
        live_update,
        camera,
        technique,
        geometry,
        material,
        placeholder,
        do_not_cache,
        additional_sizes,
    })?
    else {
        return Some(0);
    };
    #[cfg(native_stubs)]
    {
        use crate::thumbnail_manager::pregeneration::{collect, Target};
        let request = &thumbnail.request;
        collect(|| {
            thumbnail.variants.iter().map(move |variant| Target {
                source: request.source,
                key: variant.key,
                extent: variant.extent,
                age_gender: request.age_gender,
                preset: request.index,
                camera: request.camera,
                technique: request.technique,
                geometry: request.geometry,
                material: request.material,
            })
        });
    }
    let mut queue = queue();
    let mut registry = lock(&WINDOWS);
    let handle = registry.register_thumbnail(thumbnail)?;
    if let ImageObject::Thumbnail(image) = &registry.images.get(&handle)?.source {
        queue.submit(handle, image, load);
    }
    Some(handle)
}

/// A missing template object is a completed lookup with a null result.
/// A missing reader for a registered component remains an unresolved request.
fn subject(mut request: Request) -> Option<Option<(u32, Request)>> {
    let (owner, template) = thumbnail_template(request.template)?;
    if !request.resolve(template) {
        return Some(None);
    }
    if request.template != 0 && request.source.type_id == types::SIMO {
        if let Some(flags) = with_bytes(request.source, outfit_flags).ok()? {
            request.age_gender = flags;
        }
    }
    Some(Some((owner, request)))
}

fn prepare(request: Request) -> Option<Option<Thumbnail>> {
    let Some((owner, request)) = subject(request)? else {
        return Some(None);
    };
    let replacement = if request.source.type_id == types::OBJD {
        let mut catalog = request.source;
        catalog.group &= 0xff00_0000;
        with_bytes(catalog, |bytes| Ok(objd::thumbnail_instance(bytes)?))
            .ok()?
            .flatten()
    } else {
        None
    };
    Some(Some(Thumbnail::new(
        owner,
        request,
        Sizes::installed()?,
        replacement,
    )?))
}

/// An effect owns its image directly. No managed window or UI queue ticket
/// is created for a particle emitter.
#[cfg(native_stubs)]
pub(crate) fn effect_thumbnail(
    key: [u8; 16],
    template: u64,
    index: i32,
    size: i32,
    geometry: u32,
    material: u32,
) -> Option<Option<crate::saved_native_reader::swarm::textures::Image>> {
    let Some(mut thumb) = prepare(Request {
        source: resources::managed_key(key),
        template,
        index,
        size: size.try_into().ok()?,
        age_gender: 0,
        live_update: false,
        camera: 0,
        technique: 0,
        geometry,
        material,
        placeholder: 0,
        do_not_cache: false,
        additional_sizes: 0,
    })?
    else {
        return Some(None);
    };
    let primary = thumb.variants.first_mut()?;
    let bytes = load(thumb.owner, primary.key).ok()?;
    let late = bytes.is_none().then(|| {
        let picture = (primary.key, primary.extent);
        super::image_services::request_effect(thumb.owner, &thumb.request, picture)
    });
    let late = late.flatten();
    primary.state = match &bytes {
        Some(data) => State::Packed(Arc::clone(data)),
        None if late.is_some() => State::Pending,
        None => State::NeedsRender,
    };
    let mut layer = UiImageV1 {
        key: primary.key.into(),
        ..Default::default()
    };
    thumb.describe(&mut layer);
    Some(Some(crate::saved_native_reader::swarm::textures::Image {
        layer,
        bytes,
        late,
    }))
}

#[cfg(test)]
mod tests;
