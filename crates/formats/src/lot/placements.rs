use std::collections::{BTreeMap, BTreeSet};

use oh_dbpf::Tgi;

use super::{finite_float, read_inline_preset, table, CompositorPreset, Error, KeyTable, Reader};
use crate::{
    character_materials::{parse_recipe, read_step, EmbeddedRecipe, Recipe, Step},
    save_native::{self, NativePayloads},
    speedtree, types,
};

/// Saved state of the Animation component.
pub mod animation;
pub use animation::AnimationSample;
use animation::{AnimationState, SavedMotion};

/// Component tag of the saved [`AnimationState`].
pub const ANIMATION_COMPONENT: u32 = 0xee17_c6ad;
const SCRIPT_COMPONENT: u32 = 0x2317_7498;
const LOCATION_COMPONENT: u32 = 0x4619_22c8;
const FOOTPRINT_COMPONENT: u32 = 0xc807_312a;
const LIGHTING_COMPONENT: u32 = 0xda6c_50fd;
const PHYSICS_COMPONENT: u32 = 0x1a8f_eb14;
const SIM_COMPONENT: u32 = 0x2270_6efa;
const STEERING_COMPONENT: u32 = 0x61bd_317c;
/// Component tag for an object's native SACS animation owner.
pub const SACS_COMPONENT: u32 = 0x3ae9_a8e7;

/// A version-twenty placement container with an opaque record region.
#[derive(Debug)]
pub struct Placements<'a> {
    pub origin: [f32; 3],
    pub heading: f32,
    pub record_count: u32,
    /// The serialized components in each object use the version from this table.
    pub component_versions: BTreeMap<u32, u16>,
    /// Object records followed by the region's final word.
    pub records: &'a [u8],
    /// Raw model component metadata following its version word.
    pub model_metadata: &'a [u8],
    /// Zero-based OBJS record of the managed object group. The lots of an
    /// installed world have none until their first load creates it.
    pub group_record: Option<u32>,
    /// The container's own `NOBJ` table, empty if it uses the table of the world.
    pub native_table: &'a [u8],
}

impl<'a> Placements<'a> {
    /// Whether the trailer holds more than the header of an empty table.
    pub fn has_own_natives(&self) -> bool {
        self.native_table.len() > MIN_TRAILER_BYTES
    }

    /// Native objects of this container alone, indexed by its components and
    /// scripts. `None` if they use the table of the saved world instead.
    pub fn native_payloads(&self) -> Result<Option<NativePayloads<'a>>, save_native::Error> {
        if self.native_table.is_empty() {
            return Ok(None);
        }
        save_native::parse_table(self.native_table).map(Some)
    }
}

/// Common object fields that precede all serialized component data.
#[derive(Debug)]
pub struct PlacementPrefix {
    pub id: u64,
    pub components: Vec<u32>,
    pub catalog_ref: u16,
    pub preset_ref: u16,
    pub visual_ref: u16,
}

/// One object's placement transform in the coordinate system stored by the game.
#[derive(Debug)]
pub struct PlacementTransform {
    pub position: [f32; 3],
    pub rotation: [f32; 4],
    pub parent: Option<ParentSlot>,
}

/// Saved Location fields. Lot and room identifiers are runtime values.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PlacementLocation {
    pub flags: u32,
    pub x: f32,
    pub z: f32,
    pub level: i32,
}

/// A parent object and the named attachment slot stored with the child.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ParentSlot {
    pub object_id: u64,
    pub slot_hash: u32,
    pub flags: [u8; 2],
}

/// Saved instances of one procedural plant definition in the lot.
#[derive(Debug)]
pub struct PlantGroup {
    /// The source SpeedTree resource selected by the component's key ordinal.
    pub model: Tgi,
    /// Low 32 bits of the group owner's native object ID.
    pub object_id_low: u32,
    /// Individual plant positions and rotations in serialized order.
    pub instances: Vec<PlantInstance>,
}

/// One whole-plant placement in the world coordinate frame.
#[derive(Debug)]
pub struct PlantInstance {
    /// Columns of the saved affine matrix, with translation in the fourth column.
    pub columns: [[f32; 4]; 4],
    /// Uniform size factor applied to the original plant's dimensions.
    pub instance_factor: f32,
}

/// Saved state of the version 3 Footprint component.
///
/// Each state list runs parallel to the polygon list of the referenced
/// footprint resource and holds the current per-polygon flag word.
#[derive(Clone, Debug, PartialEq)]
pub struct PlacementFootprint {
    /// Component flags byte (bit 0 marks a footprint registered for routing).
    pub flags: u8,
    /// Lot key ordinal of the primary footprint resource.
    pub primary_ref: u16,
    /// Current flag words of the primary resource's polygons.
    pub primary_states: Vec<u32>,
    /// Lot key ordinal of the secondary footprint resource.
    pub secondary_ref: u16,
    /// Current flag words of the secondary resource's polygons.
    pub secondary_states: Vec<u32>,
    /// Trailing options byte.
    pub options: u8,
    /// Trailing scalar field.
    pub value: f32,
}

/// The saved link between a native placement and the managed object graph.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PlacementScript<'a> {
    /// Name of the managed class stored in this component.
    pub class_name: &'a str,
    /// The stored script flag.
    pub flag: u8,
    /// Zero-based managed object record in OBJS.
    pub managed_record: u32,
    /// Saved task-stack slot, or -1 when the object has no slot.
    pub task_stack_index: i32,
}

/// The local box and the state byte that controls its refresh on scene entry.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ModelBounds {
    /// A value of 255 requests a fresh visual proxy if the Model has a key.
    pub proxy_state: u8,
    /// Lower and upper corners in the Model component's local coordinates.
    pub corners: [[f32; 3]; 2],
}

/// Decoded data and original bytes of one placement record.
#[derive(Debug)]
pub struct Placement<'a> {
    pub prefix: PlacementPrefix,
    pub transform: Option<PlacementTransform>,
    /// Saved Location component, when present.
    pub location: Option<PlacementLocation>,
    /// The elevation offset of the Location component.
    pub location_elevation: Option<f32>,
    /// Lot-local yaw in radians. Location version 3 does not store it.
    pub location_angle: Option<f32>,
    /// Physics component's persisted line-of-sight visibility; version zero defaults to true.
    pub physics_visible_for_los: Option<bool>,
    /// First word of the Steering payload. Kind 1 participates in slot avoidance.
    pub steering_kind: Option<u32>,
    /// Age and species flags of the Steering payload from version 4; older
    /// payloads have none and the component derives them from its rig.
    pub steering_flags: Option<u32>,
    /// Saved dimmer from the version 2 Lighting component.
    pub lighting_dimmer: Option<f32>,
    /// Lot key ordinal of the Lighting component's resource.
    pub lighting_ref: Option<u16>,
    /// Colour the version 2 Lighting component stores after the dimmer;
    /// negative channels mean the resource's own colours.
    pub lighting_color: Option<[f32; 3]>,
    /// Whole-plant transforms from the legacy SpeedTree component, when available.
    pub plants: Option<PlantGroup>,
    /// Key ordinal of the attachment-slot resource referenced by this object.
    pub slots_ref: Option<u16>,
    /// Raw texture compositor payloads, including compact overrides, from the model component.
    pub texture_recipes: Vec<(Tgi, &'a [u8])>,
    /// Inline design preset from the model component, with references into the object key table.
    pub model_preset: Option<CompositorPreset<'a>>,
    /// Selected Model material-state hash, including zero when explicitly stored.
    pub model_material: Option<u32>,
    /// Combined model selector bits, kept when transferring this component.
    pub model_flags: u32,
    /// Model component resource ordinals loaded into native +8, +0x18 and +0x28.
    pub model_keys: Option<[u16; 3]>,
    /// Bounds saved with the Model component, including a point at the origin.
    pub model_bounds: Option<ModelBounds>,
    /// Resource ordinal stored by the native Animation component.
    pub animation_ref: Option<u16>,
    /// Saved controller slots in the Animation component's version 1 table.
    pub animation_controller_count: usize,
    /// Track priorities of the saved slots whose root controller is non-null.
    pub animation_tracks: Vec<u32>,
    /// Active clips in track and transition order, excluding the pending queue.
    pub animation_samples: Vec<AnimationSample>,
    /// Tracks that can play on from the saved instant.
    pub animation_motions: Vec<SavedMotion>,
    /// The highest number of a saved controller, zero without one.
    pub animation_serial: u32,
    /// Names of the saved controllers that were moving the object and cannot.
    pub animation_standing: Vec<&'static str>,
    /// NOBJ indices of the drivers listed by the SACS component.
    pub sacs_drivers: Vec<i32>,
    /// Key ordinals of the current and delayed outfits in the Sim component.
    pub sim_outfit_refs: Option<[u16; 2]>,
    /// Geometry-state hash and packed ARGB of the VisualState component.
    pub visual_state: Option<(u32, u32)>,
    /// The leading flag word of the VisualState component. Bit 0
    /// admits the object's shapes to native spatial queries.
    pub visual_state_flags: Option<u16>,
    /// Version-six script metadata if this placement has a verified managed link.
    pub script: Option<PlacementScript<'a>>,
    /// Saved per-polygon state of the Footprint component, when present.
    pub footprint: Option<PlacementFootprint>,
    /// Original record bytes, including its common prefix and all components.
    pub record_bytes: &'a [u8],
}

impl Placement<'_> {
    /// The model's first auxiliary key names the diffuse output. Portable
    /// programs can draw an image directly and need no multiplier pass.
    /// Older compact programs may have no bound output and use the pass
    /// signature below instead.
    pub fn model_diffuse_recipe(
        &self,
        keys: &KeyTable<'_>,
        rules: &BTreeMap<u32, Step>,
    ) -> Result<Option<(Tgi, Recipe)>, Error> {
        if let Some(key) = self.model_keys.and_then(|row| keys.keys.get(&row[1])) {
            if let Some(&(_, raw)) = self.texture_recipes.iter().find(|(k, _)| k == key) {
                if key.type_id == types::TXTC {
                    if let Ok(mut recipe) = parse_recipe(raw) {
                        self.attach_fabrics(&mut recipe, rules)?;
                        return Ok(Some((*key, recipe)));
                    }
                }
            }
        }
        self.diffuse_recipe(rules)
    }

    /// Resolves the compact diffuse recipe and the fabrics referenced by its draw steps.
    /// The diffuse program is identified by the image pass that modulates the color atlas.
    pub fn diffuse_recipe(
        &self,
        rules: &BTreeMap<u32, Step>,
    ) -> Result<Option<(Tgi, Recipe)>, Error> {
        let mut result = None;
        for &(key, raw) in &self.texture_recipes {
            if key.type_id != types::TXTC {
                continue;
            }
            let mut recipe = compact_recipe(raw, rules).or_else(|_| parse_recipe(raw))?;
            if !recipe.steps.iter().any(is_diffuse_multiplier) {
                continue;
            }
            if result.is_some() {
                return Err(Error::Invalid("multiple object diffuse recipes"));
            }
            self.attach_fabrics(&mut recipe, rules)?;
            result = Some((key, recipe));
        }
        Ok(result)
    }

    fn attach_fabrics(
        &self,
        recipe: &mut Recipe,
        rules: &BTreeMap<u32, Step>,
    ) -> Result<(), Error> {
        let mut seen: BTreeSet<_> = recipe.embedded.iter().filter_map(|v| v.key).collect();
        for step in &recipe.steps {
            if step.id != Some(0x0342_10a5) {
                continue;
            }
            let fabric_key = step
                .references
                .iter()
                .find(|reference| reference.property == 0xdcff_6d7b)
                .and_then(|reference| reference.key)
                .filter(|key| key.type_id == types::TXTF)
                .ok_or(Error::Invalid("object diffuse fabric reference"))?;
            if seen.insert(fabric_key) {
                let (_, bytes) = self
                    .texture_recipes
                    .iter()
                    .find(|(key, _)| *key == fabric_key)
                    .ok_or(Error::Invalid("missing inline object fabric"))?;
                recipe.embedded.push(EmbeddedRecipe {
                    key: Some(fabric_key),
                    recipe: compact_recipe(bytes, rules).or_else(|_| parse_recipe(bytes))?,
                });
            }
        }
        Ok(())
    }
}

fn is_diffuse_multiplier(step: &Step) -> bool {
    let blend = |property, value: u32| {
        step.parameters.iter().any(|parameter| {
            parameter.property == property
                && parameter.encoding == 3
                && parameter.value == value.to_le_bytes()
        })
    };
    step.id == Some(0xa152_00b1)
        && blend(0xe055_ee36, 8)
        && blend(0x048f_7567, 2)
        && step.references.iter().any(|reference| {
            reference.property == 0xf6cc_8471
                && reference.key.is_some_and(|key| key.type_id == types::DDS)
        })
}

fn compact_recipe(raw: &[u8], rules: &BTreeMap<u32, Step>) -> Result<Recipe, Error> {
    let mut header = Reader::new(raw, "compact object compositor");
    let version = header.word()?;
    if version != 8 {
        return Err(Error::Version {
            kind: "compact object compositor",
            version,
        });
    }
    let bytes = header.count()?;
    let mut body = Reader::new(header.take(bytes)?, "compact object compositor body");
    if body.array::<1>()? != [0] || header.remaining() != [0] {
        return Err(Error::Invalid("compact object compositor key tables"));
    }
    let pattern_size = body.word()?;
    let part_type = body.word()?;
    body.skip(1)?;
    let count = body.count()?;
    if body.array::<1>()? != [1] || count.checked_mul(4) != Some(body.remaining().len()) {
        return Err(Error::Invalid("compact object compositor rule list"));
    }
    let steps = (0..count)
        .map(|_| {
            rules
                .get(&body.word()?)
                .cloned()
                .ok_or(Error::Invalid("missing object compositor rule"))
        })
        .collect::<Result<_, _>>()?;
    Ok(Recipe {
        version,
        pattern_size,
        part_type,
        steps,
        embedded: Vec::new(),
    })
}

impl<'a> Placements<'a> {
    /// Resolves rule references in the model component metadata to the object key table.
    pub fn parse_texture_rules(&self, keys: &KeyTable<'_>) -> Result<BTreeMap<u32, Step>, Error> {
        let mut rules = BTreeMap::new();
        if self.model_metadata.is_empty() {
            return Ok(rules);
        }
        let mut reader = Reader::new(self.model_metadata, "object compositor dictionary");
        if reader.word()? != 2 || reader.count()? != reader.remaining().len() {
            return Err(Error::Invalid("object compositor dictionary section"));
        }
        let count = reader.count()?;
        if count > reader.remaining().len() / 8 {
            return Err(Error::Invalid("object compositor dictionary count"));
        }
        for _ in 0..count {
            let id = reader.word()?;
            let step = read_step(&mut reader, |reader| {
                let index = u16::from_le_bytes(reader.array()?);
                Ok(keys
                    .keys
                    .get(&index)
                    .copied()
                    .filter(|key| key.type_id != 0))
            })?;
            if rules.insert(id, step).is_some() {
                return Err(Error::Invalid("duplicate object compositor rule"));
            }
        }
        if !reader.remaining().is_empty() {
            return Err(Error::Invalid(
                "object compositor dictionary trailing bytes",
            ));
        }
        Ok(rules)
    }

    /// Reads the records in order. Component boundaries depend on the version
    /// table and the types of keys referenced by the model component.
    /// Reads the records in order. Component boundaries depend on the version
    /// table and the types of keys referenced by the model component.
    pub fn read_records(
        &self,
        keys: &KeyTable<'_>,
        mut visit: impl FnMut(Placement<'a>),
    ) -> Result<(), Error> {
        self.read_parts::<false>(keys, |record, _| visit(record))
    }

    /// Yields validated component boundaries for a lossless rewrite, in the
    /// same order as the component identifiers in the record prefix.
    pub fn read_record_parts(
        &self,
        keys: &KeyTable<'_>,
        visit: impl FnMut(Placement<'a>, &[&'a [u8]]),
    ) -> Result<(), Error> {
        self.read_parts::<true>(keys, visit)
    }

    fn read_parts<const KEEP: bool>(
        &self,
        keys: &KeyTable<'_>,
        mut visit: impl FnMut(Placement<'a>, &[&'a [u8]]),
    ) -> Result<(), Error> {
        let mut parts = Vec::new();
        let mut records = self.records;
        for record in 0..self.record_count {
            let (prefix, components) = parse_placement_prefix(records)?;
            let mut reader = Reader::new(components, "lot object components");
            let mut transform = None;
            let mut location = None;
            let mut location_angle = None;
            let mut location_elevation = None;
            let mut physics_visible_for_los = None;
            let mut lighting_dimmer = None;
            let mut lighting_ref = None;
            let mut lighting_color = None;
            let mut plants = None;
            let mut slots_ref = None;
            let mut steering_kind = None;
            let mut steering_flags = None;
            let mut texture_recipes = Vec::new();
            let mut model_preset = None;
            let mut model_material = None;
            let mut model_flags = 0;
            let mut model_keys = None;
            let mut model_bounds = None;
            let mut animation_ref = None;
            let mut animation_controller_count = 0;
            let mut animation_tracks = Vec::new();
            let mut animation_samples = Vec::new();
            let mut animation_motions = Vec::new();
            let mut animation_serial = 0;
            let mut animation_standing = Vec::new();
            let mut sacs_drivers = Vec::new();
            let mut sim_outfit_refs = None;
            let mut visual_state = None;
            let mut visual_state_flags = None;
            let mut script = None;
            let mut footprint = None;
            parts.clear();
            for hash in &prefix.components {
                let start = reader.remaining();
                let version = self
                    .component_versions
                    .get(hash)
                    .copied()
                    .ok_or(Error::Invalid("missing lot object component version"))?;
                let decoded = match (*hash, version) {
                    (0x54cb_7ebb, 3) => {
                        read_transform(&mut reader).map(|value| transform = Some(value))
                    }
                    (0x2ef1_e401, 0) => reader
                        .array()
                        .map(|value| {
                            slots_ref = Some(u16::from_le_bytes(value));
                        })
                        .map_err(Error::from),
                    (0x2954_e734, 13 | 14 | 16) => {
                        read_model(&mut reader, version, keys, &mut texture_recipes).map(|model| {
                            model_preset = model.preset;
                            model_material = Some(model.material);
                            model_flags = model.flags;
                            model_keys = Some(model.keys);
                            model_bounds = Some(model.bounds);
                        })
                    }
                    (0x50b3_d17c, 7 | 8) => reader
                        .array::<10>()
                        .map(|body| {
                            // Version 7 predates this flag, and its reader sets it.
                            let implied = if version == 7 { 0x800 } else { 0 };
                            visual_state_flags =
                                Some(u16::from_le_bytes([body[0], body[1]]) | implied);
                            visual_state = Some((
                                u32::from_le_bytes(body[2..6].try_into().unwrap()),
                                u32::from_le_bytes(body[6..10].try_into().unwrap()),
                            ));
                        })
                        .map_err(Error::from),
                    (ANIMATION_COMPONENT, 7) => AnimationState::read(&mut reader).map(|state| {
                        animation_ref = Some(state.rig);
                        animation_samples = state.samples();
                        animation_motions = state.motions();
                        state.visit(&mut |controller| {
                            animation_serial = controller.serial.max(animation_serial);
                        });
                        animation_standing = state.standing();
                        let tracks = state.tracks.unwrap_or_default();
                        animation_controller_count = tracks.len();
                        animation_tracks = tracks
                            .iter()
                            .filter_map(|track| track.root.as_ref().map(|_| track.priority))
                            .collect();
                    }),
                    (SIM_COMPONENT, _) => reader
                        .array::<4>()
                        .map(|body| {
                            sim_outfit_refs = Some([
                                u16::from_le_bytes([body[0], body[1]]),
                                u16::from_le_bytes([body[2], body[3]]),
                            ]);
                        })
                        .map_err(Error::from),
                    (FOOTPRINT_COMPONENT, 3) => {
                        read_footprint(&mut reader).map(|value| footprint = Some(value))
                    }
                    (SCRIPT_COMPONENT, _) => read_script(&mut reader).map(|value| script = value),
                    (PHYSICS_COMPONENT, 0) => {
                        physics_visible_for_los = Some(true);
                        Ok(())
                    }
                    (STEERING_COMPONENT, 1..=6) => {
                        read_steering(&mut reader, version).map(|(kind, flags)| {
                            steering_kind = Some(kind);
                            steering_flags = flags;
                        })
                    }
                    (PHYSICS_COMPONENT, 1) => reader
                        .array()
                        .map(|[value]| {
                            physics_visible_for_los = Some(value != 0);
                        })
                        .map_err(Error::from),
                    (LIGHTING_COMPONENT, 2) => reader
                        .array::<18>()
                        .map(|body| {
                            // The key ordinal occupies two bytes, followed by dimmer and RGB.
                            lighting_ref = Some(u16::from_le_bytes([body[0], body[1]]));
                            lighting_dimmer =
                                Some(f32::from_le_bytes([body[2], body[3], body[4], body[5]]));
                            let channel = |at: usize| {
                                f32::from_le_bytes([
                                    body[at],
                                    body[at + 1],
                                    body[at + 2],
                                    body[at + 3],
                                ])
                            };
                            lighting_color = Some([channel(6), channel(10), channel(14)]);
                        })
                        .map_err(Error::from),
                    (LOCATION_COMPONENT, 2..=4) => {
                        read_location(&mut reader, version).map(|(value, elevation, angle)| {
                            location = Some(value);
                            location_angle = angle;
                            location_elevation = Some(elevation);
                        })
                    }
                    (0xc602_cd31, 0) => {
                        read_plant_group(&mut reader, keys).map(|value| plants = value)
                    }
                    (SACS_COMPONENT, 0x101) => {
                        read_sacs(&mut reader).map(|value| sacs_drivers = value)
                    }
                    _ => skip_component(&mut reader, *hash, version),
                };
                decoded.map_err(|source| Error::Component {
                    record,
                    object: prefix.id,
                    offset: self.records.len() - reader.remaining().len(),
                    hash: *hash,
                    version,
                    source: Box::new(source),
                })?;
                if KEEP {
                    parts.push(&start[..start.len() - reader.remaining().len()]);
                }
            }
            visit(
                Placement {
                    prefix,
                    transform,
                    location,
                    location_angle,
                    location_elevation,
                    physics_visible_for_los,
                    lighting_dimmer,
                    lighting_ref,
                    lighting_color,
                    plants,
                    slots_ref,
                    steering_kind,
                    steering_flags,
                    texture_recipes,
                    model_preset,
                    model_flags,
                    model_material,
                    model_keys,
                    model_bounds,
                    animation_ref,
                    animation_controller_count,
                    animation_tracks,
                    animation_samples,
                    animation_motions,
                    animation_serial,
                    animation_standing,
                    sacs_drivers,
                    sim_outfit_refs,
                    visual_state,
                    visual_state_flags,
                    script,
                    footprint,
                    record_bytes: &records[..records.len() - reader.remaining().len()],
                },
                &parts,
            );
            records = reader.remaining();
        }
        if records.len() != 4 {
            return Err(Error::Invalid("lot object record region size"));
        }
        Ok(())
    }
}

/// Header of an empty `NOBJ` table, the smallest trailer.
const MIN_TRAILER_BYTES: usize = 28;

/// Separates a placement container's record region from the component version table.
pub fn parse_placements(bytes: &[u8]) -> Result<Placements<'_>, Error> {
    let mut reader = Reader::new(bytes, "lot object container");
    let version = reader.word()?;
    if version != 20 {
        return Err(Error::Version {
            kind: "lot objects",
            version,
        });
    }
    for expected in [types::OBJK, types::VPXY] {
        if reader.word()? != 1 || reader.word()? != expected {
            return Err(Error::Invalid("lot object dependency table tag"));
        }
        table(&mut reader, 12, "lot object dependencies")?;
    }
    let mut coordinate = || finite_float(&mut reader, "lot object frame");
    let origin = [coordinate()?, coordinate()?, coordinate()?];
    let heading = coordinate()?;
    let trailer_offset = reader.count()?;
    let trailer_bytes = reader.count()?;
    let group_record = reader.word()?;
    // Saved worlds end with the component table and leave both trailer fields zero.
    let no_trailer = trailer_offset == 0 && trailer_bytes == 0;
    if !no_trailer
        && (trailer_bytes < MIN_TRAILER_BYTES
            || trailer_offset.checked_add(trailer_bytes) != Some(bytes.len()))
    {
        return Err(Error::Invalid("lot object region descriptor"));
    }
    let record_bytes = reader.count()?;
    let record_count = reader.word()?;
    if record_bytes < 4 || (record_count as usize) > (record_bytes - 4) / 22 {
        return Err(Error::Invalid("lot object record count"));
    }
    let records = reader.take(record_bytes)?;
    let component_bytes = reader
        .remaining()
        .len()
        .checked_sub(trailer_bytes)
        .ok_or(Error::Invalid("lot object trailer length"))?;
    let mut entries = Reader::new(reader.take(component_bytes)?, "lot object component table");
    let native_table = reader.remaining();
    if !no_trailer && !native_table.starts_with(b"NOBJ") {
        return Err(Error::Invalid("lot object trailer tag"));
    }
    let mut component_versions = BTreeMap::new();
    let mut model_metadata = &[][..];
    while !entries.remaining().is_empty() {
        let hash = entries.word()?;
        let bytes = entries.count()?;
        let mut row = Reader::new(entries.take(bytes)?, "lot object component metadata");
        row.skip(2)?;
        let version = u16::from_le_bytes(row.array()?);
        if matches!((hash, version), (0x2954_e734, 13 | 14 | 16)) {
            model_metadata = row.remaining();
        }
        if component_versions.insert(hash, version).is_some() {
            return Err(Error::Invalid("duplicate lot object component"));
        }
    }
    Ok(Placements {
        origin,
        heading,
        record_count,
        component_versions,
        records,
        model_metadata,
        group_record: (group_record != u32::MAX).then_some(group_record),
        native_table,
    })
}

/// A container of an installed world in the layout of a save: without a native
/// table of its own and without the numbers that only a trailer goes with.
///
/// The objects still count their drivers in the removed table, and the record
/// of the managed group is zero. The writer of a save sets both.
pub fn without_trailer(bytes: &[u8]) -> Result<Vec<u8>, Error> {
    let parsed = parse_placements(bytes)?;
    if parsed.native_table.is_empty() {
        return Ok(bytes.to_vec());
    }
    let offset_of = |part: &[u8]| part.as_ptr() as usize - bytes.as_ptr() as usize;
    let records = offset_of(parsed.records);
    let components = records + parsed.records.len();
    let mut saved = bytes[..components].to_vec();
    // Before the length and the number of the records: offset and length of
    // the trailer, and the group.
    saved[records - 20..records - 8].fill(0);
    let end = bytes.len() - parsed.native_table.len();
    let mut entries = Reader::new(&bytes[components..end], "lot object component table");
    while !entries.remaining().is_empty() {
        let hash = entries.word()?;
        let size = entries.count()?;
        let mut row = entries.take(size)?;
        if hash == SCRIPT_COMPONENT {
            row = row
                .get(..4)
                .ok_or(Error::Invalid("lot object component metadata"))?;
        }
        saved.extend(hash.to_le_bytes());
        saved.extend((row.len() as u32).to_le_bytes());
        saved.extend(row);
    }
    Ok(saved)
}

/// Reads the common prefix and returns the remaining component stream.
pub fn parse_placement_prefix(bytes: &[u8]) -> Result<(PlacementPrefix, &[u8]), Error> {
    let mut reader = Reader::new(bytes, "lot object record");
    let id = u64::from_le_bytes(reader.array()?);
    let tag = reader.word()?;
    if tag != 10 {
        return Err(Error::Invalid("lot object record tag"));
    }
    let mut hashes = table(&mut reader, 4, "lot object component list")?;
    let mut components = Vec::with_capacity(hashes.remaining().len() / 4);
    let mut seen = BTreeSet::new();
    while !hashes.remaining().is_empty() {
        let hash = hashes.word()?;
        if !seen.insert(hash) {
            return Err(Error::Invalid("duplicate lot object record component"));
        }
        components.push(hash);
    }
    let prefix = PlacementPrefix {
        id,
        components,
        catalog_ref: u16::from_le_bytes(reader.array()?),
        preset_ref: u16::from_le_bytes(reader.array()?),
        visual_ref: u16::from_le_bytes(reader.array()?),
    };
    Ok((prefix, reader.remaining()))
}

fn read_transform(reader: &mut Reader<'_>) -> Result<PlacementTransform, Error> {
    let mut value = || finite_float(reader, "lot object transform");
    let position = [value()?, value()?, value()?];
    let rotation = [value()?, value()?, value()?, value()?];
    let id = u64::from_le_bytes(reader.array()?);
    let parent = if id == 0 {
        None
    } else {
        Some(ParentSlot {
            object_id: id,
            slot_hash: reader.word()?,
            flags: reader.array()?,
        })
    };
    Ok(PlacementTransform {
        position,
        rotation,
        parent,
    })
}

fn read_plant_group(
    reader: &mut Reader<'_>,
    keys: &KeyTable<'_>,
) -> Result<Option<PlantGroup>, Error> {
    let ordinal = u16::from_le_bytes(reader.array()?);
    let object_id_low = reader.word()?;
    let mut rows = table(reader, 68, "lot object tree instances")?;
    let Some(model) = keys
        .keys
        .get(&ordinal)
        .copied()
        .filter(|key| key.type_id == speedtree::SPT && key.instance != 0)
    else {
        return Ok(None);
    };
    let mut instances = Vec::with_capacity(rows.remaining().len() / 68);
    while !rows.remaining().is_empty() {
        let mut columns = [[0.; 4]; 4];
        for entry in columns.iter_mut().flatten() {
            *entry = f32::from_le_bytes(rows.array()?);
        }
        let instance_factor = f32::from_le_bytes(rows.array()?);
        if !instance_factor.is_finite() || !columns.iter().flatten().all(|value| value.is_finite())
        {
            return Ok(None);
        }
        instances.push(PlantInstance {
            columns,
            instance_factor,
        });
    }
    Ok((!instances.is_empty()).then_some(PlantGroup {
        model,
        object_id_low,
        instances,
    }))
}

fn read_script<'a>(reader: &mut Reader<'a>) -> Result<Option<PlacementScript<'a>>, Error> {
    let layout = reader.word()?;
    if (3..=5).contains(&layout) {
        let tail = if layout == 3 { 4 } else { 8 };
        let length = usize::from(reader.array::<1>()?[0]);
        reader.skip(length + tail)?;
        return Ok(None);
    }
    if layout != 6 {
        return Err(Error::Version {
            kind: "lot object script metadata",
            version: layout,
        });
    }

    let length = reader.count()?;
    let class_name = std::str::from_utf8(reader.take(length)?)
        .map_err(|_| Error::Invalid("lot object script class name"))?;
    let [flag] = reader.array()?;
    if flag > 1 {
        return Err(Error::Invalid("lot object script flag"));
    }
    Ok(Some(PlacementScript {
        class_name,
        flag,
        managed_record: reader.word()?,
        task_stack_index: i32::from_le_bytes(reader.array()?),
    }))
}

fn read_footprint(reader: &mut Reader<'_>) -> Result<PlacementFootprint, Error> {
    let states = |reader: &mut Reader<'_>| -> Result<Vec<u32>, Error> {
        let mut rows = table(reader, 4, "lot object footprint list")?;
        let mut values = Vec::with_capacity(rows.remaining().len() / 4);
        while !rows.remaining().is_empty() {
            values.push(rows.word()?);
        }
        Ok(values)
    };
    let [flags] = reader.array()?;
    let primary_ref = u16::from_le_bytes(reader.array()?);
    let primary_states = states(reader)?;
    let secondary_ref = u16::from_le_bytes(reader.array()?);
    let secondary_states = states(reader)?;
    let [options] = reader.array()?;
    Ok(PlacementFootprint {
        flags,
        primary_ref,
        primary_states,
        secondary_ref,
        secondary_states,
        options,
        value: f32::from_le_bytes(reader.array()?),
    })
}

fn read_location(
    reader: &mut Reader<'_>,
    version: u16,
) -> Result<(PlacementLocation, f32, Option<f32>), Error> {
    let location = PlacementLocation {
        flags: u32::from_le_bytes(reader.array()?),
        x: f32::from_le_bytes(reader.array()?),
        z: f32::from_le_bytes(reader.array()?),
        level: i32::from_le_bytes(reader.array()?),
    };
    let elevation = f32::from_le_bytes(reader.array()?);
    // Only version 3 lacks the angle.
    let angle = if version != 3 {
        Some(f32::from_le_bytes(reader.array()?))
    } else {
        None
    };
    Ok((location, elevation, angle))
}

/// For each SACS row, the loader skips `columns` words and adds the
/// following driver NOBJ index to the component's list.
fn read_sacs(reader: &mut Reader<'_>) -> Result<Vec<i32>, Error> {
    reader.skip(2)?;
    let marker = reader.array::<1>()?[0];
    let (columns, rows) = if marker == u8::MAX {
        (reader.array::<1>()?[0], reader.count()?)
    } else {
        (marker, usize::from(reader.array::<1>()?[0]))
    };
    rows.checked_mul((usize::from(columns) + 1) * 4)
        .filter(|size| *size <= reader.remaining().len())
        .ok_or(Error::Invalid("lot object SACS array size"))?;
    (0..rows)
        .map(|_| {
            reader.skip(usize::from(columns) * 4)?;
            Ok(i32::from_le_bytes(reader.array()?))
        })
        .collect()
}

/// Returns the Steering kind and, from version 4, the saved age and species flags.
fn read_steering(reader: &mut Reader<'_>, version: u16) -> Result<(u32, Option<u32>), Error> {
    let kind = u32::from_le_bytes(reader.array()?);
    if version >= 5 {
        reader.skip(4)?;
    }
    let flags = if version >= 4 {
        Some(reader.word()?)
    } else {
        None
    };
    if version >= 2 && reader.array::<1>()?[0] != 0 {
        reader.skip(28)?;
    }
    if version >= 3 {
        reader.skip(4)?;
    }
    if version >= 6 {
        reader.skip(8)?;
    }
    Ok((kind, flags))
}

fn skip_component(reader: &mut Reader<'_>, hash: u32, version: u16) -> Result<(), Error> {
    let trailing = match (hash, version) {
        (0x3fc4_0859, 2) => 0,
        (0x80d9_1e9e, 3) => {
            reader.skip(2)?;
            u32::from_be_bytes(reader.array()?) as usize
        }
        (0xc602_cd31, _) => {
            reader.skip(6)?;
            table(reader, 68, "lot object tree instances")?;
            0
        }
        _ => return Err(Error::Invalid("unsupported lot object component")),
    };
    Ok(reader.skip(trailing)?)
}

struct PlacementModel<'a> {
    preset: Option<CompositorPreset<'a>>,
    material: u32,
    flags: u32,
    keys: [u16; 3],
    bounds: ModelBounds,
}

fn read_model<'a>(
    reader: &mut Reader<'a>,
    version: u16,
    keys: &KeyTable<'_>,
    texture_recipes: &mut Vec<(Tgi, &'a [u8])>,
) -> Result<PlacementModel<'a>, Error> {
    let key_type = |index| keys.keys.get(&index).map_or(0, |key| key.type_id);
    let model_keys = [
        u16::from_le_bytes(reader.array()?),
        u16::from_le_bytes(reader.array()?),
        u16::from_le_bytes(reader.array()?),
    ];
    let count = reader.count()?;
    for _ in 0..count {
        let index = u16::from_le_bytes(reader.array()?);
        if let Some(&key) = keys
            .keys
            .get(&index)
            .filter(|key| matches!(key.type_id, types::TXTC | types::TXTF))
        {
            let start = reader.remaining();
            let layout = reader.word()?;
            if !(6..=8).contains(&layout) {
                return Err(Error::Version {
                    kind: "lot object inline compositor",
                    version: layout,
                });
            }
            let body_bytes = reader.count()?;
            reader.skip(body_bytes)?;
            let key_count = usize::from(reader.array::<1>()?[0]);
            reader.skip(key_count * 16)?;
            texture_recipes.push((key, &start[..start.len() - reader.remaining().len()]));
        }
    }
    let preset = u16::from_le_bytes(reader.array()?);
    let model_preset = (key_type(preset) != 0)
        .then(|| read_inline_preset(reader, preset, None))
        .transpose()?
        .filter(|preset| !preset.material.is_empty());
    let flags = reader.word()?;
    let material = reader.word()?;
    let [proxy_state] = reader.array()?;
    let mut corners = [[0.; 3]; 2];
    for coordinate in corners.as_flattened_mut() {
        *coordinate = f32::from_le_bytes(reader.array()?);
    }
    reader.skip(match version {
        13 => 2,
        14 => 3,
        _ => 4,
    })?;
    Ok(PlacementModel {
        preset: model_preset,
        material,
        flags,
        keys: model_keys,
        bounds: ModelBounds {
            proxy_state,
            corners,
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn record(id: u64, components: &[u32]) -> Vec<u8> {
        let mut bytes = id.to_le_bytes().to_vec();
        bytes.extend(10u32.to_le_bytes());
        bytes.extend((components.len() as u32).to_le_bytes());
        for &component in components {
            bytes.extend(component.to_le_bytes());
        }
        bytes.extend([0; 6]);
        bytes
    }

    #[test]
    fn a_container_of_a_world_takes_the_layout_of_a_save() -> Result<(), Error> {
        let records = [record(41, &[]), record(42, &[]), vec![0; 4]].concat();
        let kinds = [(SCRIPT_COMPONENT, 1), (LOCATION_COMPONENT, 4)];
        let mut saved = container(&records, 2, &kinds);
        let at = saved.len() - records.len() - 24;
        saved[at - 12..at - 8].fill(0);
        assert_eq!(without_trailer(&saved)?, saved, "a save has no trailer");

        let mut world = saved.clone();
        let script = at + records.len() + 4;
        world[script] = 8;
        world.splice(script + 8..script + 8, [0xff; 4]);
        let table = [&b"NOBJ"[..], &[7; 30]].concat();
        for (place, word) in [world.len(), table.len(), 0xffff_ffff]
            .into_iter()
            .enumerate()
        {
            let place = at - 20 + place * 4;
            world[place..place + 4].copy_from_slice(&(word as u32).to_le_bytes());
        }
        world.extend(table);
        assert!(parse_placements(&world)?.has_own_natives());
        assert_eq!(without_trailer(&world)?, saved);
        Ok(())
    }

    fn container(records: &[u8], count: u32, components: &[(u32, u16)]) -> Vec<u8> {
        let mut bytes = Vec::new();
        for word in [20, 1, types::OBJK, 0, 1, types::VPXY, 0] {
            bytes.extend(word.to_le_bytes());
        }
        bytes.extend([0; 16]); // Origin and heading.
        for word in [0, 0, 13, records.len() as u32, count] {
            bytes.extend(word.to_le_bytes());
        }
        bytes.extend(records);
        for &(component, version) in components {
            bytes.extend(component.to_le_bytes());
            bytes.extend(4u32.to_le_bytes());
            bytes.extend(0u16.to_le_bytes());
            bytes.extend(version.to_le_bytes());
        }
        bytes
    }

    #[test]
    fn model_corners_follow_the_material_and_do_not_consume_the_next_placement() {
        let component = 0x2954_e734;
        let bounds = [[-2.0_f32, 0.25, -3.], [1.25, 3.5, 2.5]];
        let keys = KeyTable {
            keys: BTreeMap::new(),
            tail: &[],
        };
        for version in [13, 14, 16] {
            let mut records = record(41, &[component]);
            records.extend([0; 16]);
            records.extend(0x1234_5678_u32.to_le_bytes());
            records.push(0xa4);
            records.extend(bounds.into_iter().flatten().flat_map(f32::to_le_bytes));
            records.extend([1, 0]);
            records.extend(vec![1; usize::from(version - 13).min(2)]);
            records.extend(record(42, &[]));
            records.extend([0; 4]);
            let data = container(&records, 2, &[(component, version)]);
            let mut rows = Vec::new();
            parse_placements(&data)
                .unwrap()
                .read_records(&keys, |p| {
                    rows.push((p.prefix.id, p.model_material, p.model_bounds))
                })
                .unwrap();
            assert_eq!(
                rows,
                [
                    (
                        41,
                        Some(0x1234_5678),
                        Some(ModelBounds {
                            proxy_state: 0xa4,
                            corners: bounds,
                        })
                    ),
                    (42, None, None)
                ]
            );
        }
    }

    #[test]
    fn reads_the_saved_lighting_dimmer_only_for_objects_with_lighting() {
        let mut first = record(42, &[LIGHTING_COMPONENT]);
        first.extend(21u16.to_le_bytes());
        for v in [1.5_f32, 1.0, 0.812, 0.565] {
            first.extend(v.to_le_bytes());
        }
        let second = record(43, &[]);
        let records = [first.as_slice(), second.as_slice(), &[0; 4]].concat();
        let data = container(&records, 2, &[(LIGHTING_COMPONENT, 2)]);
        let placements = parse_placements(&data).unwrap();
        let keys = KeyTable {
            keys: BTreeMap::new(),
            tail: &[],
        };
        let mut dimmers = Vec::new();
        placements
            .read_records(&keys, |p| {
                dimmers.push((p.prefix.id, p.lighting_ref, p.lighting_dimmer))
            })
            .unwrap();
        assert_eq!(dimmers, [(42, Some(21), Some(1.5)), (43, None, None)]);
    }

    #[test]
    fn reads_both_footprint_state_lists_without_consuming_the_next_record() {
        let mut first = record(42, &[FOOTPRINT_COMPONENT]);
        first.push(1);
        first.extend(7u16.to_le_bytes());
        first.extend(2u32.to_le_bytes());
        first.extend([0x6u32, 0x2].iter().flat_map(|word| word.to_le_bytes()));
        first.extend(9u16.to_le_bytes());
        first.extend(1u32.to_le_bytes());
        first.extend(0x4u32.to_le_bytes());
        first.push(3);
        first.extend(0.5f32.to_le_bytes());
        let second = record(43, &[]);
        let records = [first.as_slice(), second.as_slice(), &[0; 4]].concat();
        let data = container(&records, 2, &[(FOOTPRINT_COMPONENT, 3)]);
        let placements = parse_placements(&data).unwrap();
        let keys = KeyTable {
            keys: BTreeMap::new(),
            tail: &[],
        };
        let mut found = Vec::new();
        placements
            .read_records(&keys, |row| found.push(row))
            .unwrap();
        assert_eq!(
            found[0].footprint,
            Some(PlacementFootprint {
                flags: 1,
                primary_ref: 7,
                primary_states: vec![0x6, 0x2],
                secondary_ref: 9,
                secondary_states: vec![0x4],
                options: 3,
                value: 0.5,
            })
        );
        assert_eq!(found[0].record_bytes, first);
        assert_eq!(found[1].prefix.id, 43);
        assert!(found[1].footprint.is_none());
    }

    #[test]
    fn reads_location_versions_without_consuming_the_next_record() {
        for version in [2, 3, 4] {
            let mut first = record(42, &[LOCATION_COMPONENT]);
            first.extend(32_u32.to_le_bytes());
            first.extend(12.5_f32.to_le_bytes());
            first.extend((-6.25_f32).to_le_bytes());
            first.extend((-2_i32).to_le_bytes());
            first.extend(1.25_f32.to_le_bytes());
            if version != 3 {
                first.extend(0.001_f32.to_le_bytes());
            }
            let second = record(43, &[]);
            let records = [first.as_slice(), second.as_slice(), &[0; 4]].concat();
            let data = container(&records, 2, &[(LOCATION_COMPONENT, version)]);
            let placements = parse_placements(&data).unwrap();
            let keys = KeyTable {
                keys: BTreeMap::new(),
                tail: &[],
            };
            let mut found = Vec::new();
            placements
                .read_records(&keys, |row| found.push(row))
                .unwrap();
            let location = found[0].location.unwrap();
            assert_eq!(found[0].location_angle, (version != 3).then_some(0.001));
            assert_eq!(found[1].location_angle, None);
            assert_eq!(found[0].location_elevation, Some(1.25));
            assert_eq!(found[1].location_elevation, None);
            assert_eq!(
                (location.flags, location.x, location.z, location.level),
                (32, 12.5, -6.25, -2)
            );
            assert_eq!(found[0].record_bytes, first);
            assert_eq!(found[1].prefix.id, 43);
            assert_eq!(found[1].record_bytes, second);
            assert!(found[1].location.is_none());
        }
    }

    #[test]
    fn older_visual_state_has_the_same_body_and_implies_one_flag() {
        let component = 0x50b3_d17c;
        let keys = KeyTable {
            keys: BTreeMap::new(),
            tail: &[],
        };
        for (version, flags) in [(7, 0x801), (8, 1)] {
            let mut records = record(42, &[component]);
            records.extend([1, 0]);
            records.extend(7_u32.to_le_bytes());
            records.extend(9_u32.to_le_bytes());
            records.extend([0; 4]);
            let data = container(&records, 1, &[(component, version)]);
            let mut found = Vec::new();
            parse_placements(&data)
                .unwrap()
                .read_records(&keys, |row| {
                    found.push((row.visual_state, row.visual_state_flags))
                })
                .unwrap();
            assert_eq!(found, [(Some((7, 9)), Some(flags))]);
        }
    }

    #[test]
    fn reads_saved_script_links_and_both_steering_pose_shapes() {
        let id = 0xaabb_ccdd_1122_3344;
        let mut first = record(id, &[STEERING_COMPONENT, SCRIPT_COMPONENT]);
        first.extend(1u32.to_le_bytes());
        first.extend([0; 8]);
        first.push(1);
        first.extend([0; 40]);
        let name = b"Fixture.SimpleObject";
        first.extend(6u32.to_le_bytes());
        first.extend((name.len() as u32).to_le_bytes());
        first.extend(name);
        first.push(1);
        first.extend(14u32.to_le_bytes());
        first.extend(9u32.to_le_bytes());

        let mut second = record(id + 1, &[STEERING_COMPONENT]);
        second.extend([0; 8]);
        second.extend(0x440u32.to_le_bytes());
        second.extend([0; 13]);
        let records = [first.as_slice(), second.as_slice(), &[0; 4]].concat();
        let data = container(
            &records,
            2,
            &[(STEERING_COMPONENT, 6), (SCRIPT_COMPONENT, 1)],
        );
        let parsed = parse_placements(&data).unwrap();
        let keys = KeyTable {
            keys: BTreeMap::new(),
            tail: &[],
        };
        let mut found = Vec::new();
        parsed
            .read_records(&keys, |placement| found.push(placement))
            .unwrap();
        assert_eq!(found.len(), 2);
        assert_eq!(found[0].prefix.id, id);
        assert_eq!(found[0].record_bytes, first);
        assert_eq!(found[0].steering_kind, Some(1));
        assert_eq!(
            found[0].script,
            Some(PlacementScript {
                class_name: "Fixture.SimpleObject",
                flag: 1,
                managed_record: 14,
                task_stack_index: 9,
            })
        );
        assert_eq!(found[1].prefix.id, id + 1);
        assert_eq!(found[1].record_bytes, second);
        assert_eq!(found[1].steering_kind, Some(0));
        assert_eq!(found[0].steering_flags, Some(0));
        assert_eq!(found[1].steering_flags, Some(0x440));
        assert_eq!(found[1].script, None);
    }

    #[test]
    fn reports_an_unconfirmed_component_without_scanning_for_the_next_record() {
        let animator = 0xee17_c6ad;
        let mut records = record(42, &[animator]);
        records.extend([0, 0, 1]);
        for word in [1u32, 1, 0, 1, 0x1234_abcd] {
            records.extend(word.to_le_bytes());
        }
        records.extend(record(43, &[]));
        records.extend([0; 4]);
        let data = container(&records, 2, &[(animator, 7)]);
        let parsed = parse_placements(&data).unwrap();
        let keys = KeyTable {
            keys: BTreeMap::new(),
            tail: &[],
        };
        let error = parsed
            .read_records(&keys, |_| panic!("visited an unsupported record"))
            .unwrap_err();
        // The object, the type and the place are what a report needs.
        let stop = record(42, &[animator]).len() + 3 + 5 * 4;
        assert_eq!(
            error.to_string(),
            format!(
                "lot object #0 000000000000002A, component EE17C6AD v7, \
                 byte {stop} of the records: unknown animation controller 1234ABCD"
            )
        );
    }

    #[test]
    fn rejects_duplicate_record_component_tags() {
        let data = record(42, &[SCRIPT_COMPONENT, SCRIPT_COMPONENT]);
        assert!(matches!(
            parse_placement_prefix(&data),
            Err(Error::Invalid("duplicate lot object record component"))
        ));
    }

    proptest! {
        #[test]
        fn parsing_arbitrary_placement_and_companion_bytes_does_not_panic(data in prop::collection::vec(any::<u8>(), 0..512)) {
            let _ = parse_placement_prefix(&data);
            if let Ok(placements) = parse_placements(&data) {
                let keys = KeyTable {
                    keys: BTreeMap::new(),
                    tail: &[],
                };
                let _ = placements.read_records(&keys, |_| {});
            }
            let _ = super::super::parse_key_table(&data);
        }
    }

    #[test]
    fn reads_saved_steering_with_or_without_a_pose() {
        // Version 3 appends a number, 4 the flags and 5 a word before them.
        for (version, pose_at, flag, length) in [
            (1, None, 0, 4),
            (2, Some(4), 0, 5),
            (2, Some(4), 1, 33),
            (3, Some(4), 0, 9),
            (3, Some(4), 1, 37),
            (4, Some(8), 0, 13),
            (4, Some(8), 1, 41),
            (5, Some(12), 0, 17),
            (5, Some(12), 1, 45),
            (6, Some(12), 0, 25),
            (6, Some(12), 1, 53),
        ] {
            let mut data = vec![0; length + 1];
            data[..4].copy_from_slice(&3u32.to_le_bytes());
            if let Some(at) = pose_at {
                data[at] = flag;
            }
            if version >= 4 {
                let at = pose_at.unwrap();
                data[at - 4..at].copy_from_slice(&0x420u32.to_le_bytes());
            }
            data[length] = 0xa7;
            let mut reader = Reader::new(&data, "saved steering");
            let flags = (version >= 4).then_some(0x420);
            assert_eq!(read_steering(&mut reader, version).unwrap(), (3, flags));
            assert_eq!(reader.remaining(), [0xa7]);
            let mut truncated = Reader::new(&data[..length - 1], "saved steering");
            assert!(read_steering(&mut truncated, version).is_err());
        }
    }

    #[test]
    fn reads_the_driver_index_at_the_end_of_each_sacs_row() {
        // Short form: two skipped bytes, one column, two rows.
        let mut data = vec![0, 0, 1, 2];
        for word in [0x1111_1111_u32, 7, 0x2222_2222, u32::MAX] {
            data.extend(word.to_le_bytes());
        }
        data.push(0xa7);
        let mut reader = Reader::new(&data, "saved SACS");
        assert_eq!(read_sacs(&mut reader).unwrap(), [7, -1]);
        assert_eq!(reader.remaining(), [0xa7]);
        assert!(read_sacs(&mut Reader::new(&data[..data.len() - 2], "saved SACS")).is_err());

        // Long form: marker 0xFF, the column count and a 32-bit row count.
        let mut data = vec![0, 0, 0xff, 0];
        data.extend(1_u32.to_le_bytes());
        data.extend(3_u32.to_le_bytes());
        assert_eq!(
            read_sacs(&mut Reader::new(&data, "saved SACS")).unwrap(),
            [3]
        );
    }

    #[test]
    fn empty_saved_model_preset_ends_at_the_material_length() {
        let mut data: Vec<_> = [2u32, 2, 0]
            .into_iter()
            .flat_map(u32::to_le_bytes)
            .collect();
        data.extend([1, 3, 0, 0xa7]);
        let mut model = Reader::new(&data, "saved model preset");
        let preset = read_inline_preset(&mut model, 7, None).unwrap();
        assert!(preset.references.is_empty());
        assert_eq!(model.remaining(), [1, 3, 0, 0xa7]);

        let mut surface = Reader::new(&data, "surface preset");
        let preset = read_inline_preset(&mut surface, 7, Some(2)).unwrap();
        assert_eq!(preset.references, [3]);
        assert_eq!(surface.remaining(), [0xa7]);
    }

    fn inline(rules: &[u32]) -> Vec<u8> {
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&8u32.to_le_bytes());
        bytes.extend_from_slice(&(15 + rules.len() as u32 * 4).to_le_bytes());
        bytes.push(0);
        bytes.extend_from_slice(&0u32.to_le_bytes());
        bytes.extend_from_slice(&4u32.to_le_bytes());
        bytes.push(0);
        bytes.extend_from_slice(&(rules.len() as u32).to_le_bytes());
        bytes.push(1);
        for rule in rules {
            bytes.extend_from_slice(&rule.to_le_bytes());
        }
        bytes.push(0);
        bytes
    }

    #[test]
    fn resolves_compact_diffuse_and_its_own_fabric_from_the_rule_dictionary() {
        let key = |type_id, instance| Tgi {
            type_id,
            group: 0,
            instance,
        };
        let image = key(types::DDS, 5);
        let fabric = key(types::TXTF, 6);
        let diffuse = key(types::TXTC, 7);
        let specular = key(types::TXTC, 8);
        let keys = KeyTable {
            keys: BTreeMap::from([(3, image), (4, fabric)]),
            tail: &[],
        };
        let mut entries = Vec::new();
        let word = |entries: &mut Vec<u8>, id: u32| entries.extend_from_slice(&id.to_le_bytes());
        let record = |entries: &mut Vec<u8>, id, encoding, bytes: &[u8]| {
            word(entries, id);
            entries.extend_from_slice(&[0, encoding]);
            entries.extend_from_slice(bytes);
        };
        word(&mut entries, 1);
        record(&mut entries, 0x6877_20a6, 7, &0xa152_00b1u32.to_le_bytes());
        record(&mut entries, 0xe055_ee36, 3, &8u32.to_le_bytes());
        record(&mut entries, 0x048f_7567, 3, &2u32.to_le_bytes());
        record(&mut entries, 0xf6cc_8471, 12, &3u16.to_le_bytes());
        word(&mut entries, 0);
        word(&mut entries, 2);
        record(&mut entries, 0x6877_20a6, 7, &0x0342_10a5u32.to_le_bytes());
        record(&mut entries, 0xdcff_6d7b, 12, &4u16.to_le_bytes());
        word(&mut entries, 0);
        word(&mut entries, 3);
        record(&mut entries, 0x6877_20a6, 7, &0x9cd1_269du32.to_le_bytes());
        word(&mut entries, 0);
        let mut metadata = Vec::new();
        word(&mut metadata, 2);
        word(&mut metadata, 4 + entries.len() as u32);
        word(&mut metadata, 3);
        metadata.extend(entries);
        let placements = Placements {
            origin: [0.; 3],
            heading: 0.,
            record_count: 0,
            component_versions: BTreeMap::new(),
            records: &[],
            model_metadata: &metadata,
            group_record: None,
            native_table: &[],
        };
        let rules = placements.parse_texture_rules(&keys).unwrap();
        let first = inline(&[2, 1]);
        let second = inline(&[2]);
        let nested = inline(&[3]);
        let mut placement = Placement {
            prefix: PlacementPrefix {
                id: 1,
                components: Vec::new(),
                catalog_ref: 0,
                preset_ref: 0,
                visual_ref: 0,
            },
            transform: None,
            plants: None,
            slots_ref: None,
            steering_kind: None,
            steering_flags: None,
            location: None,
            location_angle: None,
            location_elevation: None,
            physics_visible_for_los: None,
            lighting_dimmer: None,
            lighting_ref: None,
            lighting_color: None,
            texture_recipes: vec![(specular, &second), (fabric, &nested), (diffuse, &first)],
            model_preset: None,
            model_material: None,
            model_flags: 0,
            model_keys: None,
            model_bounds: None,
            animation_ref: None,
            animation_controller_count: 0,
            animation_tracks: Vec::new(),
            animation_samples: Vec::new(),
            animation_motions: Vec::new(),
            animation_serial: 0,
            animation_standing: Vec::new(),
            sacs_drivers: Vec::new(),
            sim_outfit_refs: None,
            visual_state: None,
            visual_state_flags: None,
            script: None,
            footprint: None,
            record_bytes: &[],
        };
        let (key, recipe) = placement.diffuse_recipe(&rules).unwrap().unwrap();
        assert_eq!(key, diffuse);
        assert_eq!(recipe.steps[1].references[0].key, Some(image));
        assert_eq!(recipe.embedded[0].key, Some(fabric));
        assert_eq!(recipe.embedded[0].recipe.steps[0].id, Some(0x9cd1_269d));
        placement.texture_recipes.remove(1);
        assert!(placement.diffuse_recipe(&rules).is_err());
        // A newly saved model may use complete property streams instead of
        // compact rule IDs. Its assigned diffuse channel wins even when it
        // has no multiplier or the first TXTC is the specular channel.
        let portable =
            crate::character_materials::encode_recipe(&compact_recipe(&second, &rules).unwrap())
                .unwrap();
        let fabric_data =
            crate::character_materials::encode_recipe(&compact_recipe(&nested, &rules).unwrap())
                .unwrap();
        let mut keys = keys;
        keys.keys.insert(9, diffuse);
        placement.model_keys = Some([1, 9, 2]);
        placement.texture_recipes = vec![
            (specular, &first),
            (diffuse, &portable),
            (fabric, &fabric_data),
        ];
        let (bound, program) = placement
            .model_diffuse_recipe(&keys, &rules)
            .unwrap()
            .unwrap();
        assert_eq!(bound, diffuse);
        assert_eq!(program.steps[0].id, Some(0x0342_10a5));
        assert_eq!(program.embedded[0].key, Some(fabric));
        assert_eq!(program.embedded[0].recipe.steps[0].id, Some(0x9cd1_269d));
        for len in 0..first.len() {
            assert!(compact_recipe(&first[..len], &rules).is_err());
        }
    }

    #[test]
    fn model_component_preserves_inline_payload_and_skips_other_links() {
        let catalog = Tgi {
            type_id: types::OBJD,
            group: 0,
            instance: 4,
        };
        let recipe = Tgi {
            type_id: types::TXTC,
            group: 0,
            instance: 5,
        };
        let preset_key = Tgi {
            type_id: 0x044a_e110,
            group: 0,
            instance: 6,
        };
        let keys = KeyTable {
            keys: BTreeMap::from([(1, catalog), (2, recipe), (3, preset_key)]),
            tail: &[],
        };
        let mut data = vec![0; 6];
        data.extend_from_slice(&2u32.to_le_bytes());
        data.extend_from_slice(&1u16.to_le_bytes());
        data.extend_from_slice(&2u16.to_le_bytes());
        let start = data.len();
        data.extend_from_slice(&8u32.to_le_bytes());
        data.extend_from_slice(&2u32.to_le_bytes());
        data.extend_from_slice(&[1, 2, 0]);
        let end = data.len();
        data.extend_from_slice(&[0; 2 + 37]);
        data.push(0xff);
        let mut reader = Reader::new(&data, "test model component");
        let mut found = Vec::new();
        assert!(read_model(&mut reader, 16, &keys, &mut found)
            .unwrap()
            .preset
            .is_none());
        assert_eq!(found, [(recipe, &data[start..end])]);
        assert_eq!(reader.remaining(), [0xff]);

        data.truncate(end);
        data.extend_from_slice(&3u16.to_le_bytes());
        let material = [0x42, 0, 7];
        for word in [7u32, 0x80, material.len() as u32] {
            data.extend_from_slice(&word.to_le_bytes());
        }
        data.extend_from_slice(&material);
        data.push(2);
        for reference in [2u16, 1] {
            data.extend_from_slice(&reference.to_le_bytes());
        }
        let mut truncated = Reader::new(&data[..data.len() - 1], "test truncated model preset");
        assert!(matches!(
            read_model(&mut truncated, 16, &keys, &mut Vec::new()),
            Err(Error::Truncated(_))
        ));

        let mut strict = Reader::new(&data[end + 2..], "test compositor preset");
        assert!(matches!(
            read_inline_preset(&mut strict, 3, Some(2)),
            Err(Error::Invalid("compositor preset version"))
        ));
        data.extend_from_slice(&[0; 37]);
        let model_component = 0x2954_e734;
        let mut records = 3u64.to_le_bytes().to_vec();
        for word in [10u32, 1, model_component] {
            records.extend_from_slice(&word.to_le_bytes());
        }
        records.extend_from_slice(&[0; 6]);
        records.extend_from_slice(&data);
        records.extend_from_slice(&[0; 4]);
        let placements = Placements {
            origin: [0.; 3],
            heading: 0.,
            record_count: 1,
            component_versions: BTreeMap::from([(model_component, 16)]),
            records: &records,
            model_metadata: &[],
            group_record: None,
            native_table: &[],
        };
        placements
            .read_records(&keys, |placement| {
                let preset = placement.model_preset.expect("inline design preset");
                assert_eq!(preset.external_ordinal, 3);
                assert_eq!(preset.version, 7);
                assert_eq!(preset.flags, 0x80);
                assert_eq!(preset.material, material);
                assert_eq!(preset.references, [2, 1]);
                assert_eq!(placement.texture_recipes, [(recipe, &data[start..end])]);
            })
            .unwrap();
    }

    #[test]
    fn empty_model_design_envelope_leaves_the_next_field_in_place() {
        let keys = KeyTable {
            keys: BTreeMap::from([(
                1,
                Tgi {
                    type_id: 0x044a_e110,
                    group: 0,
                    instance: 3,
                },
            )]),
            tail: &[],
        };
        let mut data = vec![0; 6];
        data.extend(0u32.to_le_bytes()); // No inline texture files.
        data.extend(1u16.to_le_bytes());
        for word in [2u32, 2, 0] {
            data.extend(word.to_le_bytes());
        }
        data.extend([0x7f; 37]);
        data.push(0xcb);
        let mut reader = Reader::new(&data, "test empty model design envelope");
        // An empty design preset is consumed and then dropped, as the viewer has no material for it.
        assert!(read_model(&mut reader, 16, &keys, &mut Vec::new())
            .unwrap()
            .preset
            .is_none());
        assert_eq!(reader.remaining(), [0xcb]);
    }

    #[test]
    fn reads_cluster_transforms_and_retains_the_common_object_transform() {
        let plant = Tgi {
            type_id: speedtree::SPT,
            group: 7,
            instance: 5,
        };
        let keys = KeyTable {
            keys: BTreeMap::from([(2, plant)]),
            tail: &[],
        };
        let id = 0x0123_4567_89ab_cdefu64;
        let mut records = id.to_le_bytes().to_vec();
        let transform = 0x54cb_7ebbu32;
        let trees = 0xc602_cd31u32;
        for word in [10u32, 2, transform, trees] {
            records.extend(word.to_le_bytes());
        }
        records.extend([0; 6]);
        for component in [4f32, 1., 6., 0., 0., 0., 1.] {
            records.extend(component.to_le_bytes());
        }
        records.extend(0u64.to_le_bytes());
        records.extend(2u16.to_le_bytes());
        records.extend((id as u32).to_le_bytes());
        records.extend(2u32.to_le_bytes());
        let axes = [[0f32, 0., -1., 0.], [0., 1., 0., 0.], [1., 0., 0., 0.]];
        let positions = [[4., 1., 6., 1.], [8., 2., 3., 1.]];
        let factors = [1.25f32, 0.75];
        for (position, factor) in positions.into_iter().zip(factors) {
            for value in axes.into_iter().chain([position]).flatten().chain([factor]) {
                records.extend(value.to_le_bytes());
            }
        }
        records.extend(0u32.to_le_bytes());
        let placements = Placements {
            origin: [0.; 3],
            heading: 0.,
            record_count: 1,
            component_versions: BTreeMap::from([(transform, 3), (trees, 0)]),
            records: &records,
            model_metadata: &[],
            group_record: None,
            native_table: &[],
        };
        let mut visited = 0;
        placements
            .read_records(&keys, |entry| {
                assert_eq!(entry.transform.unwrap().position, [4., 1., 6.]);
                let plants = entry.plants.unwrap();
                assert_eq!(plants.model, plant);
                assert_eq!(plants.object_id_low, id as u32);
                assert_eq!(plants.instances.len(), 2);
                for ((instance, position), factor) in
                    plants.instances.iter().zip(positions).zip(factors)
                {
                    assert_eq!(instance.columns, [axes[0], axes[1], axes[2], position]);
                    assert_eq!(instance.instance_factor, factor);
                }
                visited += 1;
            })
            .unwrap();
        assert_eq!(visited, 1);
    }
}
