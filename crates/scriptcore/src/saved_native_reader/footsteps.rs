//! How a step sounds. Two words follow the name of its event: the ground
//! under the walker and what the walker has on its feet. Clips that belong
//! to a saddle or a collar are named the same way.
//!
//! See `docs/scriptcore/Audio.md`, «Шаги».

use std::collections::{hash_map::Entry, HashMap};
use std::sync::{LazyLock, Mutex, PoisonError};

use anyhow::{anyhow, Context, Result};
use oh_dbpf::{Package, Tgi};
use oh_formats::{casp, objd, sim_presets, types};
use oh_world::native_objects::NativeObjects;

use super::{lot_queries::with_world, puddles, rooms, snow, sound_objects, Reader, READERS};
use crate::rain_puddles::Part;

/// Modifiers that name the ground and the footwear.
pub(super) const FLOOR: u32 = 0xa9c9_e4eb;
pub(super) const FOOTWEAR: u32 = 0xc581_d868;
/// Modifiers for the sounds of a saddle and of a collar.
pub(super) const TACK: u32 = 0xaa8b_d079;
pub(super) const TAGS: u32 = 0xedae_3772;

/// The word of a floor whose product has none.
const DEFAULT_FLOOR: &str = "cpet";
const PUDDLE: &str = "puddle";
const PAVED: &str = "cment";
pub(super) const SNOW: &str = "snow";

/// Kinds of parts of an outfit.
const BODY: u32 = 4;
const BOTTOM: u32 = 6;
const SHOES: u32 = 7;
const COLLAR: u32 = 0x33;
const SADDLE: u32 = 0x34;

/// A bottom with this clothing flag also covers the feet.
const WITH_SHOES: u32 = 1 << 19;

/// The species in the age, gender and species word of an outfit.
const SPECIES: u32 = 0xcf00;
const HORSE: u32 = 0x200;
const CAT: u32 = 0x300;
const LARGE_DOG: u32 = 0x400;
const SMALL_DOG: u32 = 0x500;

/// The word of a ground material, by its index in the terrain types.
fn ground_word(index: u32) -> &'static str {
    match index {
        1..=5 | 31 | 32 => PAVED,
        6 => DEFAULT_FLOOR,
        7..=10 | 14 | 15 | 18 | 19 => "gravel",
        12 | 13 | 33 => "grass",
        17 => "lino",
        20 | 21 | 27 | 28 | 34 => "marble",
        22 | 23 => "sand",
        24 | 25 => "wood",
        26 => "wdeck",
        29 => "metal",
        35..=39 => PUDDLE,
        _ => "generic",
    }
}

/// The word of the floor under `owner`.
pub(super) fn floor(owner: u64) -> Result<String> {
    let position = READERS
        .read()
        .map_err(|_| anyhow!("saved reader lock poisoned"))?
        .active
        .as_ref()
        .and_then(|reader| reader.world.world_pose(owner))
        .context("walker without a place")?
        .position;
    if snow::lies_at(position).context("snow at the walker")? {
        return Ok(SNOW.into());
    }
    let package = crate::save_resource_scope::active_package()?;
    let package = package.as_deref().context("missing mounted world")?;
    let mut readers = READERS
        .lock()
        .map_err(|_| anyhow!("saved reader lock poisoned"))?;
    let reader = readers.active.as_mut().context("missing reader")?;
    let Ground { bare, rugs } = under(reader, package, position)?;
    drop(readers);
    let rain = || puddles::lies_at(position).ok().context("rain puddles");
    word(&rugs, sound_objects::covering, rain, bare)
}

/// The first rug with a word names the step. Rain comes next, before any
/// floor or road.
fn word(
    rugs: &[u64],
    covering: impl Fn(u64) -> Option<String>,
    rain: impl FnOnce() -> Result<bool>,
    bare: Result<String>,
) -> Result<String> {
    match rugs.iter().find_map(|&rug| covering(rug)) {
        Some(word) => Ok(word),
        None if rain()? => Ok(PUDDLE.into()),
        None => bare,
    }
}

/// The answer about `owner`, or `None` with one line in the log for each
/// check that failed.
pub(super) fn known<T>(owner: u64, what: &str, ask: fn(u64) -> Result<T>) -> Option<T> {
    ask(owner)
        .map_err(|error| report(what, owner, &format!("{error:#}")))
        .ok()
}

fn report(what: &str, owner: u64, check: &str) {
    let mut readers = READERS.lock().unwrap_or_else(PoisonError::into_inner);
    let Some(reader) = readers.active.as_mut() else {
        return;
    };
    if super::is_new_clip_failure(reader, check, what) {
        eprintln!("STEP_SOUND_UNRESOLVED what={what} owner={owner:016X} check={check}");
    }
}

/// The rugs of the world, by handle. An object keeps its product, so each
/// is looked at once.
#[derive(Default)]
pub(super) struct Rugs {
    /// The first handle not looked at yet.
    next: u32,
    guids: Vec<u64>,
    products: HashMap<Tgi, bool>,
}

impl Rugs {
    #[cfg(test)]
    pub(super) fn known(guids: Vec<u64>) -> Self {
        Self {
            guids,
            ..Self::default()
        }
    }

    pub(super) fn guids(&self) -> &[u64] {
        &self.guids
    }

    /// Whether there is no object that [`Self::update`] has not looked at.
    pub(super) fn saw_all(&self, world: &NativeObjects) -> bool {
        world.iter_from(self.next).next().is_none()
    }

    /// Looks at the new objects. A product that cannot be read is no rug;
    /// the last such error is returned.
    fn update(&mut self, world: &NativeObjects) -> Result<()> {
        let mut result = Ok(());
        for (handle, object) in world.iter_from(self.next) {
            let product = object.catalog.filter(|key| key.type_id == types::OBJD);
            if let Some(key) = product {
                let covers = match self.products.entry(key) {
                    Entry::Occupied(known) => *known.get(),
                    Entry::Vacant(entry) => {
                        let covers = covers_floor(key).unwrap_or_else(|error| {
                            result = Err(error.context(format!("product {key}")));
                            false
                        });
                        *entry.insert(covers)
                    }
                };
                if covers {
                    self.guids.push(object.guid);
                }
            }
            self.next = handle + 1;
        }
        result
    }
}

fn covers_floor(key: Tgi) -> Result<bool> {
    let data = crate::object_factory::saved_or_catalog(key)?;
    let routing = data.as_deref().map(objd::routing).transpose()?;
    Ok(routing.is_some_and(|routing| routing.covers_floor()))
}

pub(super) fn update_rugs(reader: &mut Reader) {
    if let Err(error) = reader.rugs.update(&reader.world) {
        let check = format!("{error:#}");
        if super::is_new_clip_failure(reader, &check, "rug") {
            eprintln!("STEP_SOUND_UNRESOLVED what=rug check={check}");
        }
    }
}

/// Reads what the first step would read, while the world loads: the products
/// of all objects and the lots. A step reads what is still missing.
pub(crate) fn prepare() {
    let Ok(Some(package)) = crate::save_resource_scope::active_package() else {
        return;
    };
    let mut readers = READERS.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(reader) = readers.active.as_mut() {
        update_rugs(reader);
        // Fills the cache that all lot queries share.
        let _ = with_world(reader, Some(&package), |_| Ok(()));
    }
}

/// What one look at a lot tells of the floor under a point.
struct Place {
    lot: u64,
    part: Part,
    layer: Option<u32>,
    finish: u16,
    wet: bool,
    /// The rugs on the tile, and the rugs that cannot be placed.
    rugs: [Vec<u64>; 2],
}

/// What lies under a point.
pub(in crate::saved_native_reader) struct Ground {
    /// The word of the floor without its rugs.
    pub bare: Result<String>,
    pub rugs: Vec<u64>,
}

pub(in crate::saved_native_reader) fn under(
    reader: &mut Reader,
    package: &Package,
    position: [f32; 3],
) -> Result<Ground> {
    let [x, _, z] = position;
    update_rugs(reader);
    let rugs = &reader.rugs;
    let place = with_world(reader, Some(package), |world| {
        let Some(lot) = world.lot_containing(x, z)? else {
            return Ok(None);
        };
        let local = lot.local(position);
        let level = lot.nearest_level(local, false)?;
        let part = Part::at([local.x, local.z], level);
        let [left, near] = part.tile.map(|i| i as f32);
        let (right, far) = (left + 1., near + 1.);
        let tile = [[left, near], [right, near], [right, far], [left, far]];
        let layer = lot.layer(level);
        let sector = part.sector.trailing_zeros() as usize;
        Ok(Some(Place {
            lot: lot.id,
            part,
            layer,
            finish: match layer {
                Some(_) => lot.floor_finish(part.tile, level, sector)?,
                None => 0,
            },
            wet: lot.wet_floor(local, level)?,
            rugs: world.placed_among(lot.id, &tile, level, &rugs.guids)?,
        }))
    });
    let Some(mut place) = place.ok().context("invalid floor geometry")? else {
        let bare = off_lot(reader, package, [x, z]);
        return Ok(Ground { bare, rugs: vec![] });
    };
    let [rugs, unknown] = std::mem::take(&mut place.rugs);
    for rug in unknown {
        // It leaves the floor bare.
        let name = format!("rug {rug:016X}");
        if super::is_new_clip_failure(reader, "placement", &name) {
            eprintln!("STEP_SOUND_UNRESOLVED what=rug rug={rug:016X} check=placement");
        }
    }
    let bare = bare(reader, package, &place);
    Ok(Ground { bare, rugs })
}

fn off_lot(reader: &mut Reader, package: &Package, point: [f32; 2]) -> Result<String> {
    let roads = reader.routing.as_ref().and_then(|r| r.roads.as_ref());
    if roads.is_some_and(|r| r.on_road(point) || r.on_sidewalk(point, true)) {
        return Ok(PAVED.into());
    }
    let index = rooms::terrain_surface::ground(reader, package, point)?;
    Ok(ground_word(index).into())
}

fn bare(reader: &mut Reader, package: &Package, place: &Place) -> Result<String> {
    let &Place { lot, part, .. } = place;
    if place.wet || rooms::terrain_surface::has_puddle(reader, package, lot, part)? {
        return Ok(PUDDLE.into());
    }
    let (layer, finish) = (place.layer, place.finish);
    let name = rooms::terrain_surface::finish_name(reader, package, lot, part, layer, finish)?;
    Ok(match name {
        Some(material) if material.is_empty() => DEFAULT_FLOOR.into(),
        Some(material) => material,
        None => {
            let index = rooms::terrain_surface::lot_ground(reader, package, lot, part)?;
            ground_word(index).into()
        }
    })
}

/// What the modifiers ask of an outfit.
#[derive(Debug, Default, PartialEq)]
pub(super) struct Wearer {
    species: u32,
    /// Empty when no part has a word.
    shoes: String,
    saddle: bool,
    collar: bool,
}

struct Clothing<'a> {
    /// The slot of the outfit, not the category of the part.
    kind: u32,
    clothing_flags: u32,
    shoes: &'a str,
}

impl Wearer {
    fn new<'a>(species: u32, parts: impl IntoIterator<Item = Clothing<'a>>) -> Self {
        let mut wearer = Self {
            species: species & SPECIES,
            ..Self::default()
        };
        let mut found = false;
        for part in parts {
            wearer.collar |= part.kind == COLLAR;
            wearer.saddle |= part.kind == SADDLE;
            let covers_feet = if part.clothing_flags & WITH_SHOES != 0 {
                BOTTOM
            } else {
                SHOES
            };
            if found || part.shoes.is_empty() {
                continue;
            }
            if part.kind == covers_feet {
                wearer.shoes = part.shoes.into();
                found = true;
            } else if part.kind == BODY && wearer.shoes.is_empty() {
                wearer.shoes = part.shoes.into();
            }
        }
        wearer
    }

    /// The second word of a step. Snow hides the footwear.
    pub(super) fn footwear(&self, snow: bool) -> &str {
        match (self.species, snow) {
            (0 | 0x100 | HORSE, true) => "sim",
            (_, true) => "paw",
            (HORSE, _) => "horse",
            (CAT, _) => "cat",
            (LARGE_DOG, _) => "ldog",
            (SMALL_DOG, _) => "sdog",
            (0x600, _) => "deer",
            (0x700, _) => "raccoon",
            _ if self.shoes.is_empty() => "bare",
            _ => &self.shoes,
        }
    }

    pub(super) fn tack(&self) -> &'static str {
        if self.species == HORSE && self.saddle {
            "saddle"
        } else {
            "bareback"
        }
    }

    /// Whether a bell hangs on this pet.
    pub(super) fn has_tags(&self) -> bool {
        self.collar && matches!(self.species, CAT | LARGE_DOG | SMALL_DOG)
    }
}

/// Clothing flags and the word for steps, by part. Installed parts do not
/// change while the game runs.
type Parts = HashMap<Tgi, Option<(u32, String)>>;
static PARTS: LazyLock<Mutex<Parts>> = LazyLock::new(Default::default);

/// What `owner` wears now. An object that is no Sim goes barefoot.
pub(super) fn wearer(owner: u64) -> Result<Wearer> {
    let outfit = READERS
        .read()
        .map_err(|_| anyhow!("saved reader lock poisoned"))?
        .active
        .as_ref()
        .and_then(|reader| reader.components.get(&owner)?.sim_outfit.flatten());
    let Some(outfit) = outfit else {
        return Ok(Wearer::default());
    };
    let outfit = crate::resources::with_outfit(outfit, |bytes| {
        sim_presets::parse_simo(bytes).map_err(Into::into)
    })?;
    let mut known = PARTS.lock().unwrap_or_else(PoisonError::into_inner);
    for key in outfit.parts.iter().filter_map(|part| part.key) {
        if let Entry::Vacant(entry) = known.entry(key) {
            entry.insert(part(key)?);
        }
    }
    let clothes = outfit.parts.iter().filter_map(|part| {
        let (clothing_flags, shoes) = known.get(&part.key?)?.as_ref()?;
        Some(Clothing {
            kind: part.category?,
            clothing_flags: *clothing_flags,
            shoes,
        })
    });
    let species = outfit.appearance.age_gender_species();
    Ok(Wearer::new(species, clothes))
}

fn part(key: Tgi) -> Result<Option<(u32, String)>> {
    let vfs = crate::resources::player_vfs()?;
    let Some(entry) = vfs.find(&key) else {
        return Ok(None);
    };
    let bytes = vfs.read(&entry)?;
    let part = casp::parse(&bytes)?;
    let units: Vec<_> = part
        .shoe_material_utf16be
        .chunks_exact(2)
        .map(|unit| u16::from_be_bytes([unit[0], unit[1]]))
        .collect();
    let word = String::from_utf16_lossy(&units).to_ascii_lowercase();
    Ok(Some((part.clothing_flags, word)))
}

#[cfg(test)]
mod tests;
