use bevy_ecs::component::Component;
use oh_formats::lot::ModelBounds;

use super::NativeObjects;

mod color;
mod jet_rate;
mod scratch;
mod visibility;
pub use color::{ColorMessage, ColorMessage as OpacityMessage, ModelColor, TRANSPARENT};
pub use jet_rate::JetRate;
pub use scratch::SCRATCH_FIXUP;

pub(super) struct SceneMessage {
    entity: bevy_ecs::entity::Entity,
    action: SceneAction,
}

enum SceneAction {
    Register(bool),
    Scratch(bool),
    Visibility(bool),
    SuppressModel(bool),
    Blend {
        target: f32,
        duration: f32,
        reset: bool,
    },
    Material(u32),
    Geometry(u32),
    Opacity(OpacityMessage),
    Tint(ColorMessage),
}

/// Render-facing material weight after scene updates, indexed by the full saved GUID.
/// A revision change invalidates each drawable bound to this model.
#[derive(Component, Debug, Default)]
pub struct ModelDrawState {
    /// Set by the scene message pump, independently of object manager membership.
    pub in_default_scene: bool,
    /// Visibility from the object, its parent and the scene gates, independent of registration.
    pub hidden: bool,
    /// Suppress this mesh alone. Do not hide attached effects or children.
    pub do_not_draw: bool,
    pub propagate_fade: bool,
    /// Scene model flag `0x20` keeps the model fully opaque during fades.
    pub never_fade: bool,
    /// Named shader property switches and visual override effects of the scene model.
    pub shader_switches: std::collections::BTreeMap<u32, bool>,
    pub visual_overrides: std::collections::BTreeMap<u32, Vec<f32>>,
    /// Occult appearance filters retained by the model but switched off by None.
    pub disabled_fixups: std::collections::BTreeSet<u32>,
    /// Whether the stored tan fixup uses the female (kind 10) coloration.
    pub tan_fixup_female: bool,
    pub blend_weight: Option<f32>,
    /// The last opacity message delivered to the scene model.
    pub opacity: Option<OpacityMessage>,
    /// Current scene color, which can trail the packed VisualState target.
    pub color: ModelColor,
    pub revision: u64,
    /// Per-group shader inputs selected from the model's MTST.
    pub bound_materials: Vec<oh_formats::rcol::MaterialVariant>,
    pub bound_geometry: Vec<oh_formats::rcol::mlod::GeometryVariant>,
}

/// The two animation vectors of a meteor shadow, with the frame clock first.
pub const METEOR_SHADOW: u32 = 0x0954_9326;
pub const VAMPIRE_FIXUP: u32 = 0x09ff_7876;
pub const HEAT_VISION_FIXUP: u32 = 0x0a8a_2eb5;
pub const GENIE_FIXUP: u32 = 0x0c92_9e36;
pub const WEREWOLF_FIXUP: u32 = 0x0d64_5077;
pub const ALIEN_FIXUP: u32 = 0x0cd3_7d4a;
pub const JET_RATE: u32 = 0x0d91_794e;

const SWITCHABLE_FIXUPS: [u32; 5] = [
    VAMPIRE_FIXUP,
    HEAT_VISION_FIXUP,
    GENIE_FIXUP,
    WEREWOLF_FIXUP,
    ALIEN_FIXUP,
];

/// Scene selectors 2 through 6 use a property that can be reactivated.
pub fn switchable_fixup(kind: u16) -> Option<u32> {
    SWITCHABLE_FIXUPS
        .get(usize::from(kind.checked_sub(2)?))
        .copied()
}
pub const TAN_FIXUP: u32 = 0x2463_ae7d;
/// Frosted glass of a vehicle (`eVisualOverrideTypes.FrostedGlass`).
pub const FROSTED_GLASS: u32 = 0x0d64_6e03;

#[derive(Component)]
struct SnowSceneExcluded;

/// VisualState fade bits carried by scene message `07A02860`.
#[derive(Clone, Copy)]
enum FadeFlag {
    Propagate,
    Never,
}

#[derive(Component, Clone)]
pub struct CatalogMaterials {
    pub base_geometry: std::sync::Arc<[oh_formats::rcol::mlod::GeometryVariant]>,
    pub materials: std::sync::Arc<[oh_formats::rcol::MaterialVariant]>,
    pub geometry: std::sync::Arc<[oh_formats::rcol::mlod::GeometryVariant]>,
}

impl CatalogMaterials {
    /// A mesh uses its first matching MTST entry. A zero or unknown name
    /// selects the base MATD, already carried by the unmodified model.
    fn overrides(&self, name: u32) -> impl Iterator<Item = &oh_formats::rcol::MaterialVariant> {
        let mut selected = std::collections::HashSet::new();
        self.materials.iter().filter(move |entry| {
            name != 0 && entry.name == name && selected.insert((entry.lod, entry.group))
        })
    }
}

/// Restored Model and VisualState fields, owned by the object's ECS entity.
#[derive(Component, Clone, Copy, Debug)]
pub struct Appearance {
    pub model_source: Option<oh_dbpf::Tgi>,
    /// The Model component restores its local bounds even with a null model key.
    pub saved_model_bounds: Option<ModelBounds>,
    /// The VPXY whose bounds the Model component last loaded on a model
    /// change. Without one the initial or restored bounds remain active.
    pub bounds_source: Option<oh_dbpf::Tgi>,
    pub material: Option<u32>,
    pub visual: Option<VisualState>,
}

#[derive(Clone, Copy, Debug)]
pub struct VisualState {
    /// Zero means use the scene's lighting.
    pub light_rig: u32,
    visibility: visibility::Flags,
    pub propagate_fade: bool,
    /// VisualState bit `0x200`, set by `World_ObjectSetNeverFade`.
    pub never_fade: bool,
    /// VisualState bit `0x40`: the object lies on the world's active lot.
    /// The loader clears it. The lot object traversal sets it.
    pub on_active_lot: bool,
    pub do_not_draw: bool,
    /// The ghost look last requested: its type, then the Sim's age, gender
    /// and species. A type above zero sets the ghost flag (`0x10000`).
    pub ghost: [u32; 2],
    snow_blockers: u32,
    pub geometry: u32,
    pub argb: u32,
    pub material_target: f32,
}

/// Scene-side interpolation established by a VisualState material-blend message.
#[derive(Component, Debug)]
pub struct MaterialBlend {
    pub weight: f32,
    start: f32,
    target: f32,
    duration: f32,
    elapsed: f32,
}

impl MaterialBlend {
    fn new(target: f32, duration: f32, reset: bool, current: f32) -> Self {
        let start = if reset { 0. } else { current };
        Self {
            weight: start,
            start,
            target: target.clamp(0., 1.),
            duration: duration.max(0.01),
            elapsed: 0.,
        }
    }

    fn advance(&mut self, seconds: f32) {
        self.elapsed = (self.elapsed + seconds).clamp(0., self.duration);
        let t = self.elapsed / self.duration;
        self.weight = if t >= 0.98 {
            self.target
        } else {
            (1. - t) * self.start + t * self.target
        };
    }
}

impl Appearance {
    /// Defaults installed by the Model and VisualState component constructors.
    pub fn from_catalog(has_model: bool, has_visual_state: bool) -> Self {
        Self::from_saved(
            has_model.then_some(0),
            has_visual_state.then_some((0, u32::MAX)),
        )
    }

    pub fn from_saved(material: Option<u32>, visual: Option<(u32, u32)>) -> Self {
        Self {
            model_source: None,
            saved_model_bounds: None,
            bounds_source: None,
            material,
            visual: visual.map(|(geometry, argb)| VisualState {
                light_rig: 0,
                visibility: visibility::Flags::catalog(),
                propagate_fade: false,
                never_fade: false,
                on_active_lot: false,
                do_not_draw: false,
                ghost: [0; 2],
                snow_blockers: 0,
                geometry,
                argb,
                material_target: 1.,
            }),
        }
    }

    /// The named material state and geometry state, without the zero names.
    fn states(&self) -> [Option<u32>; 2] {
        let geometry = self.visual.map(|visual| visual.geometry);
        [self.material, geometry].map(|name| name.filter(|&name| name != 0))
    }

    /// Publish the native component changes and identify any downstream scene work.
    pub fn apply(&mut self, command: Command) -> Changes {
        let mut dirty = Changes::default();
        match command {
            Command::Material {
                name,
                duration,
                transition,
            } => {
                if let Some(material) = self.material.as_mut() {
                    if let Some(visual) = self.visual.as_mut() {
                        let target = if transition { 1. } else { 0. };
                        if visual.material_target != target || transition {
                            visual.material_target = target;
                            dirty.blend = Some((target, duration, transition));
                        }
                    }
                    if *material != name {
                        *material = name;
                        dirty.material = true;
                    }
                }
            }
            Command::Geometry(name) => {
                if let Some(visual) = self.visual.as_mut() {
                    if name != 0 && visual.geometry != name {
                        visual.geometry = name;
                        dirty.geometry = true;
                    }
                }
            }
            Command::Opacity { target, duration }
            | Command::OpacityTransition {
                target, duration, ..
            } => {
                if let Some(visual) = self.visual.as_mut() {
                    let argb =
                        (visual.argb & 0x00ff_ffff) | (u32::from(color::channel(target)) << 24);
                    let start = match command {
                        Command::OpacityTransition { start, .. } => Some(color::channel(start)),
                        _ => None,
                    };
                    if start.is_some() || visual.argb != argb {
                        dirty.opacity_start = start;
                        visual.argb = argb;
                        dirty.opacity = Some(duration);
                    }
                }
            }
            Command::ColorTint {
                rgb,
                duration,
                explicit,
            } => {
                if let Some(visual) = self.visual.as_mut() {
                    dirty.tint = color::set_tint(&mut visual.argb, rgb, duration, explicit);
                }
            }
        }
        dirty
    }
}

pub enum Command {
    Material {
        name: u32,
        duration: f32,
        transition: bool,
    },
    Geometry(u32),
    Opacity {
        target: f32,
        duration: f32,
    },
    OpacityTransition {
        start: f32,
        duration: f32,
        target: f32,
    },
    ColorTint {
        rgb: [f32; 3],
        duration: f32,
        explicit: bool,
    },
}

#[derive(Default, Debug, PartialEq)]
pub struct Changes {
    pub material: bool,
    pub geometry: bool,
    pub opacity: Option<f32>,
    /// Packed explicit starting alpha, including zero for a forced fade-in.
    pub opacity_start: Option<u8>,
    pub tint: Option<ColorMessage>,
    pub blend: Option<(f32, f32, bool)>,
}

impl NativeObjects {
    /// Native snow notifications skip owners with the Sim or Effect component.
    pub fn exclude_snow_scene(&mut self, guid: u64) {
        self.touch(guid);
        if let Some(entity) = self
            .handle_for_guid(guid)
            .and_then(|h| self.entity_for_handle(h))
        {
            self.world.entity_mut(entity).insert(SnowSceneExcluded);
        }
    }
    pub fn has_visual_state(&self, owner: u64) -> bool {
        self.handle_for_guid(owner)
            .and_then(|h| self.entity_for_handle(h))
            .and_then(|e| self.world.get::<Appearance>(e))
            .is_some_and(|a| a.visual.is_some())
    }

    /// An explicit rig survives a model replacement on this object.
    pub fn light_rig(&self, owner: u64) -> Option<u32> {
        let entity = self.entity_for_handle(self.handle_for_guid(owner)?)?;
        Some(self.world.get::<Appearance>(entity)?.visual?.light_rig)
    }

    /// Only a changed rig publishes a new draw state.
    pub fn set_light_rig(&mut self, owner: u64, id: u32) -> Option<bool> {
        let entity = self.entity_for_handle(self.handle_for_guid(owner)?)?;
        let mut appearance = self.world.get_mut::<Appearance>(entity)?;
        let visual = appearance.visual.as_mut()?;
        if visual.light_rig == id {
            return Some(false);
        }
        visual.light_rig = id;
        self.touch(owner);
        Some(true)
    }

    /// `World_ObjectSetGhostState` stores the ghost look in VisualState.
    /// The original also sends it to the scene
    /// as message `0x22`. Returns `false` without a VisualState.
    pub fn set_ghost_state(
        &mut self,
        owner: u64,
        ghost_type: u32,
        age_gender_species: u32,
    ) -> bool {
        self.touch(owner);
        let Some(entity) = self
            .handle_for_guid(owner)
            .and_then(|h| self.entity_for_handle(h))
        else {
            return false;
        };
        let Some(mut appearance) = self.world.get_mut::<Appearance>(entity) else {
            return false;
        };
        let Some(visual) = appearance.visual.as_mut() else {
            return false;
        };
        visual.ghost = [ghost_type, age_gender_species];
        true
    }

    /// The ghost look the scene last received, all zeroes for a living object.
    pub fn ghost_state(&self, owner: u64) -> Option<[u32; 2]> {
        let entity = self.entity_for_handle(self.handle_for_guid(owner)?)?;
        Some(self.world.get::<Appearance>(entity)?.visual?.ghost)
    }

    /// Whether the scene model of the object draws with this fixup now.
    pub fn has_visual_fixup(&self, owner: u64, property: u32) -> bool {
        self.model_draw_state(owner)
            .is_some_and(|draw| draw.visual_overrides.contains_key(&property))
    }

    /// The version-eight loader clears the propagate-fade bit before PostLoad.
    pub fn propagate_fade(&mut self, owner: u64, enabled: bool) -> bool {
        self.touch(owner);
        self.set_fade_flag(owner, enabled, FadeFlag::Propagate)
    }

    /// A model-only gate. Visibility of the object for queries and slot
    /// propagation is deliberately separate.
    pub fn set_model_suppressed(&mut self, owner: u64, suppressed: bool) -> Option<bool> {
        let entity = self.entity_for_handle(self.handle_for_guid(owner)?)?;
        let mut state = self.world.get_mut::<Appearance>(entity)?;
        let visual = state.visual.as_mut()?;
        if visual.do_not_draw == suppressed {
            return Some(false);
        }
        visual.do_not_draw = suppressed;
        self.material_messages.push_back(SceneMessage {
            entity,
            action: SceneAction::SuppressModel(suppressed),
        });
        self.touch(owner);
        Some(true)
    }

    /// Stores VisualState bit `0x40`. A change resends the object's visibility
    /// state to the scene. Returns `None` without a VisualState, otherwise
    /// whether the bit changed.
    pub fn set_on_active_lot(&mut self, owner: u64, on: bool) -> Option<bool> {
        self.touch(owner);
        let entity = self.entity_for_handle(self.handle_for_guid(owner)?)?;
        let mut appearance = self.world.get_mut::<Appearance>(entity)?;
        let visual = appearance.visual.as_mut()?;
        if visual.on_active_lot == on {
            return Some(false);
        }
        visual.on_active_lot = on;
        let shown = visual.visibility.shown();
        self.material_messages.push_back(SceneMessage {
            entity,
            action: SceneAction::Visibility(shown),
        });
        Some(true)
    }

    /// VisualState bit `0x40`, or `None` without a VisualState.
    pub fn on_active_lot(&self, owner: u64) -> Option<bool> {
        let entity = self.entity_for_handle(self.handle_for_guid(owner)?)?;
        Some(self.world.get::<Appearance>(entity)?.visual?.on_active_lot)
    }

    /// VisualState's ghost flag is independent of visibility and alpha.
    pub fn is_ghost(&self, owner: u64) -> bool {
        self.handle_for_guid(owner)
            .and_then(|h| self.entity_for_handle(h))
            .and_then(|e| self.world.get::<Appearance>(e))
            .and_then(|a| a.visual)
            .is_some_and(|v| v.ghost[0] != 0)
    }

    /// `World_ObjectSetNeverFade` toggles VisualState bit `0x200`, which the
    /// loader also clears. The scene stores it as model flag `0x20`.
    pub fn set_never_fade(&mut self, owner: u64, enabled: bool) -> bool {
        self.touch(owner);
        self.set_fade_flag(owner, enabled, FadeFlag::Never)
    }

    fn set_fade_flag(&mut self, owner: u64, enabled: bool, flag: FadeFlag) -> bool {
        self.touch(owner);
        let Some(entity) = self
            .handle_for_guid(owner)
            .and_then(|h| self.entity_for_handle(h))
        else {
            return false;
        };
        let Some(mut appearance) = self.world.get_mut::<Appearance>(entity) else {
            return false;
        };
        let Some(visual) = appearance.visual.as_mut() else {
            return false;
        };
        let stored = match flag {
            FadeFlag::Propagate => &mut visual.propagate_fade,
            FadeFlag::Never => &mut visual.never_fade,
        };
        if *stored == enabled {
            return false;
        }
        *stored = enabled;
        if let Some(mut draw) = self.world.get_mut::<ModelDrawState>(entity) {
            match flag {
                FadeFlag::Propagate => draw.propagate_fade = enabled,
                FadeFlag::Never => draw.never_fade = enabled,
            }
            draw.revision = draw.revision.wrapping_add(1);
        }
        true
    }

    /// Scene message `0x24` updates a model's fixup effect. With no values,
    /// it enables `Renderer/AlienFixupLOD` (`0x0CD37D4A`) or replaces the
    /// frosted glass property (`0x0D646E03`), depending on the property key.
    /// `Renderer/TanFixupLOD` (`0x2463AE7D`) takes nine coloration values
    /// and the female flag.
    pub fn set_visual_fixup(
        &mut self,
        owner: u64,
        property: u32,
        values: Vec<f32>,
        female: bool,
    ) -> bool {
        self.touch(owner);
        let Some(entity) = self
            .handle_for_guid(owner)
            .and_then(|h| self.entity_for_handle(h))
        else {
            return false;
        };
        if !self.has_visual_state(owner) {
            return false;
        }
        if let Some(mut draw) = self.world.get_mut::<ModelDrawState>(entity) {
            if property == TAN_FIXUP {
                draw.tan_fixup_female = female;
            }
            draw.disabled_fixups.remove(&property);
            draw.visual_overrides.insert(property, values);
            draw.revision = draw.revision.wrapping_add(1);
        }
        true
    }

    /// Setting None is a reset of this model, distinct from
    /// removing selector zero. Unrelated material properties survive it.
    pub fn reset_visual_overrides(&mut self, owner: u64) -> bool {
        self.update_visual_overrides(owner, None)
    }

    pub fn remove_visual_override(&mut self, owner: u64, kind: u16) -> bool {
        self.update_visual_overrides(owner, Some(kind))
    }

    fn update_visual_overrides(&mut self, owner: u64, remove: Option<u16>) -> bool {
        self.touch(owner);
        let Some(entity) = self
            .handle_for_guid(owner)
            .and_then(|h| self.entity_for_handle(h))
        else {
            return false;
        };
        if !self.has_visual_state(owner) {
            return false;
        }
        if let Some(mut draw) = self.world.get_mut::<ModelDrawState>(entity) {
            if let Some(kind) = remove {
                let property = match kind {
                    1 => METEOR_SHADOW,
                    2 => VAMPIRE_FIXUP,
                    3 => HEAT_VISION_FIXUP,
                    4 => GENIE_FIXUP,
                    6 => ALIEN_FIXUP,
                    7 | 10 => TAN_FIXUP,
                    8 => FROSTED_GLASS,
                    9 => JET_RATE,
                    _ => return true,
                };
                draw.disabled_fixups.remove(&property);
                draw.visual_overrides.remove(&property);
                if property == TAN_FIXUP {
                    draw.tan_fixup_female = false;
                }
            } else {
                for property in SWITCHABLE_FIXUPS {
                    if draw.visual_overrides.remove(&property).is_some() {
                        draw.disabled_fixups.insert(property);
                    }
                }
                for property in [METEOR_SHADOW, TAN_FIXUP, FROSTED_GLASS, JET_RATE] {
                    draw.visual_overrides.remove(&property);
                }
                draw.tan_fixup_female = false;
            }
            draw.revision = draw.revision.wrapping_add(1);
        }
        true
    }

    /// A script changes reason 2. Catalog reason 3 survives every script toggle.
    /// The scene's two independent snow switches use the aggregate mask.
    pub fn restore_snow_reasons(
        &mut self,
        owner: u64,
        catalog: Option<bool>,
        parent: bool,
    ) -> bool {
        self.touch(owner);
        let Some(entity) = self
            .handle_for_guid(owner)
            .and_then(|h| self.entity_for_handle(h))
        else {
            return false;
        };
        let Some(mut appearance) = self.world.get_mut::<Appearance>(entity) else {
            return false;
        };
        let Some(visual) = appearance.visual.as_mut() else {
            return false;
        };
        if let Some(catalog) = catalog {
            visual.snow_blockers = (visual.snow_blockers & !(1 << 20)) | u32::from(catalog) << 20;
        }
        visual.snow_blockers = (visual.snow_blockers & !(1 << 18)) | u32::from(parent) << 18;
        visual.snow_blockers != 0
    }

    /// Sets the script reason and returns whether attached children must follow.
    ///
    /// A changed aggregate also reaches the children of an owner without the
    /// Sim or Effect component: their parent reason takes the new aggregate.
    pub fn set_leaf_snow(&mut self, owner: u64, enabled: bool, seasons: bool) -> Option<bool> {
        self.touch(owner);
        self.change_snow(owner, seasons, |blockers| {
            if enabled {
                blockers & !(1 << 19)
            } else {
                blockers | 1 << 19
            }
        })
    }

    /// Takes the parent's aggregate as reason 1, restoring the catalog reason when given.
    ///
    /// Returns, like [`Self::set_leaf_snow`], whether this child's children must follow.
    pub fn inherit_parent_snow(
        &mut self,
        owner: u64,
        catalog: Option<bool>,
        parent_blocked: bool,
        seasons: bool,
    ) -> Option<bool> {
        self.touch(owner);
        self.change_snow(owner, seasons, |blockers| {
            let blockers = match catalog {
                Some(catalog) => (blockers & !(1 << 20)) | u32::from(catalog) << 20,
                None => blockers,
            };
            (blockers & !(1 << 18)) | u32::from(parent_blocked) << 18
        })
    }

    /// The aggregate snow block of a VisualState owner.
    pub fn snow_blocked(&self, owner: u64) -> Option<bool> {
        let entity = self.entity_for_handle(self.handle_for_guid(owner)?)?;
        let visual = self.world.get::<Appearance>(entity)?.visual.as_ref()?;
        Some(visual.snow_blockers & 0x1e0000 != 0)
    }

    fn change_snow(
        &mut self,
        owner: u64,
        seasons: bool,
        change: impl FnOnce(u32) -> u32,
    ) -> Option<bool> {
        self.touch(owner);
        let entity = self
            .handle_for_guid(owner)
            .and_then(|h| self.entity_for_handle(h))?;
        let mut appearance = self.world.get_mut::<Appearance>(entity)?;
        let visual = appearance.visual.as_mut()?;
        let before = visual.snow_blockers;
        visual.snow_blockers = change(before);
        let after = visual.snow_blockers;
        // Native notifications skip owners with the Sim or Effect component entirely.
        if self.world.get::<SnowSceneExcluded>(entity).is_some() || self.effect(owner).is_some() {
            return Some(false);
        }
        let changed = (before & 0x1e0000 == 0) != (after & 0x1e0000 == 0);
        if seasons {
            if let Some(mut draw) = self.world.get_mut::<ModelDrawState>(entity) {
                // Restore the catalog exclusion when the scene first binds to the model.
                if changed || (before != 0 && !draw.shader_switches.contains_key(&0x7bfe_f7db)) {
                    draw.shader_switches
                        .insert(0x7bfe_f7db, after & 0x1e0000 != 0);
                    draw.shader_switches
                        .insert(0x38dd_71a4, after & 0x1c0000 != 0);
                    draw.revision = draw.revision.wrapping_add(1);
                }
            }
        }
        Some(changed)
    }

    /// Copy model resources independently of transient visibility, scene
    /// membership, shader switches, fades and inherited parent state.
    pub fn copy_model_components(&mut self, source: u64, target: u64) {
        let Some(entity) = self
            .handle_for_guid(source)
            .and_then(|id| self.entity_for_handle(id))
        else {
            return;
        };
        if let Some(original) = self.world.get::<Appearance>(entity).copied() {
            let mut fresh =
                Appearance::from_catalog(original.material.is_some(), original.visual.is_some());
            fresh.material = original.material;
            fresh.model_source = original.model_source;
            fresh.saved_model_bounds = original.saved_model_bounds;
            fresh.bounds_source = original.bounds_source;
            self.restore_appearance(target, fresh);
        }
        if let Some(materials) = self.catalog_bindings(source).cloned() {
            self.bind_catalog_materials(target, materials);
        }
        // The new node draws the copied material state. The geometry state of
        // the copy is the one of the catalog.
        self.queue_saved_look(target);
    }

    pub fn restore_appearance(&mut self, owner: u64, appearance: Appearance) {
        self.touch(owner);
        let Some(handle) = self.handle_for_guid(owner) else {
            return;
        };
        if let Some(entity) = self.entity_for_handle(handle) {
            if let Some(visual) = appearance.visual {
                if let Some(mut object) = self.world.get_mut::<super::NativeObjectState>(entity) {
                    object.spatial.query_visible = visual.visibility.own();
                }
            }
            let tree = self
                .world
                .get::<super::NativeObjectState>(entity)
                .is_some_and(|object| object.spatial.tree);
            if appearance.material.is_some() || tree {
                self.add_scene_node(handle, entity, &appearance);
            }
            self.world.entity_mut(entity).insert(appearance);
        }
    }

    /// A Model and a Tree each draw through one node of the scene.
    fn add_scene_node(
        &mut self,
        handle: u32,
        entity: bevy_ecs::entity::Entity,
        appearance: &Appearance,
    ) {
        // Saved models have already joined their scene. A detached
        // creation needs an explicit entry or a successful manager add.
        self.world.entity_mut(entity).insert(ModelDrawState {
            in_default_scene: !self.dynamic.contains_key(&handle),
            hidden: appearance.scene_hidden(),
            do_not_draw: appearance.visual.is_some_and(|v| v.do_not_draw),
            color: appearance
                .visual
                .map(|v| ModelColor::new(v.argb))
                .unwrap_or_default(),
            ..Default::default()
        });
    }

    pub fn update_appearance(&mut self, owner: u64, command: Command) -> Changes {
        self.touch(owner);
        let Some(entity) = self
            .handle_for_guid(owner)
            .and_then(|h| self.entity_for_handle(h))
        else {
            return Changes::default();
        };
        let Some(mut state) = self.world.get_mut::<Appearance>(entity) else {
            return Changes::default();
        };
        let changes = state.apply(command);
        let material = state.material;
        if let Some(tint) = changes.tint {
            self.material_messages.push_back(SceneMessage {
                entity,
                action: SceneAction::Tint(tint),
            });
        }
        if let (Some(visual), Some(duration)) = (state.visual, changes.opacity) {
            let rgb = visual.argb & 0x00ff_ffff;
            self.material_messages.push_back(SceneMessage {
                entity,
                action: SceneAction::Opacity(OpacityMessage {
                    duration,
                    force: changes.opacity_start.is_some(),
                    start_argb: rgb | (u32::from(changes.opacity_start.unwrap_or_default()) << 24),
                    target_argb: visual.argb,
                }),
            });
        }
        if let Some(visual) = state.visual.filter(|_| changes.geometry) {
            self.material_messages.push_back(SceneMessage {
                entity,
                action: SceneAction::Geometry(visual.geometry),
            });
        }
        if let Some((target, duration, reset)) = changes.blend {
            self.material_messages.push_back(SceneMessage {
                entity,
                action: SceneAction::Blend {
                    target,
                    duration,
                    reset,
                },
            });
        }
        if let Some(name) = material.filter(|_| changes.material) {
            self.material_messages.push_back(SceneMessage {
                entity,
                action: SceneAction::Material(name),
            });
        }
        changes
    }

    pub fn bind_catalog_materials(&mut self, owner: u64, bindings: CatalogMaterials) {
        self.touch(owner);
        if let Some(entity) = self
            .handle_for_guid(owner)
            .and_then(|h| self.entity_for_handle(h))
        {
            self.world.entity_mut(entity).insert(bindings);
        }
    }

    pub fn can_bind_material(
        &self,
        owner: u64,
        name: u32,
        mut has_texture: impl FnMut(oh_dbpf::Tgi) -> bool,
    ) -> bool {
        let Some(bindings) = self.catalog_bindings(owner) else {
            return false;
        };
        bindings
            .overrides(name)
            .all(|v| v.textures.iter().all(|t| has_texture(t.texture)))
    }

    /// A model without mesh groups keeps its original triangles for any name.
    pub fn can_bind_geometry(&self, owner: u64, name: u32) -> bool {
        name != 0 && self.catalog_bindings(owner).is_some()
    }

    pub fn catalog_bindings(&self, owner: u64) -> Option<&CatalogMaterials> {
        self.world
            .get(self.entity_for_handle(self.handle_for_guid(owner)?)?)
    }

    pub fn saved_model_source(&self, owner: u64) -> Option<oh_dbpf::Tgi> {
        self.world
            .get::<Appearance>(self.entity_for_handle(self.handle_for_guid(owner)?)?)?
            .model_source
    }

    /// The Model component's key at `+8`, as `World_ObjectSetModel` compares
    /// it. `None` when the object has no Model component,
    /// `Some(false)` when the key is already the current one.
    pub fn set_model_source(
        &mut self,
        owner: u64,
        key: oh_dbpf::Tgi,
        bounds: Option<oh_dbpf::Tgi>,
    ) -> Option<bool> {
        self.touch(owner);
        let entity = self.entity_for_handle(self.handle_for_guid(owner)?)?;
        let mut appearance = self.world.get_mut::<Appearance>(entity)?;
        appearance.material?;
        let current = appearance.model_source.unwrap_or(oh_dbpf::Tgi {
            type_id: 0,
            group: 0,
            instance: 0,
        });
        if current == key {
            return Some(false);
        }
        appearance.model_source = Some(key);
        // Bounds that cannot be read leave the previous ones in place.
        if bounds.is_some() {
            appearance.saved_model_bounds = None;
            appearance.bounds_source = bounds;
        }
        // A new MODL may fail to resolve. Never fall back to the previous LOD's bindings.
        self.world.entity_mut(entity).remove::<CatalogMaterials>();
        if let Some(mut draw) = self.world.get_mut::<ModelDrawState>(entity) {
            draw.bound_materials.clear();
            draw.bound_geometry.clear();
            draw.revision = draw.revision.wrapping_add(1);
        }
        Some(true)
    }

    /// Local corners read from the placement until a new model supplies its own.
    pub fn saved_model_bounds(&self, owner: u64) -> Option<ModelBounds> {
        self.world
            .get::<Appearance>(self.entity_for_handle(self.handle_for_guid(owner)?)?)?
            .saved_model_bounds
    }

    /// The VPXY a model change took the Model component's bounds from.
    pub fn model_bounds_source(&self, owner: u64) -> Option<oh_dbpf::Tgi> {
        self.world
            .get::<Appearance>(self.entity_for_handle(self.handle_for_guid(owner)?)?)?
            .bounds_source
    }

    pub fn model_draw_state(&self, owner: u64) -> Option<&ModelDrawState> {
        self.world
            .get(self.entity_for_handle(self.handle_for_guid(owner)?)?)
    }

    /// Whether the scene node of the object is one of a Model. A Tree has a
    /// node too, but no model that a script could replace.
    pub fn has_model_node(&self, owner: u64) -> bool {
        let object = self.handle_for_guid(owner).and_then(|h| self.get(h));
        self.model_draw_state(owner).is_some()
            && !object.is_some_and(|object| object.spatial.tree && !object.spatial.model)
    }

    /// Current packed modulation color of the object's VisualState.
    pub fn visual_argb(&self, owner: u64) -> Option<u32> {
        let entity = self.entity_for_handle(self.handle_for_guid(owner)?)?;
        Some(self.world.get::<Appearance>(entity)?.visual?.argb)
    }

    /// Re-register an existing model with the default scene at the next frame.
    /// A queued message belongs to this entity only, even if its GUID is reused.
    pub fn queue_model_scene_entry(&mut self, owner: u64) -> bool {
        self.queue_model_action(owner, SceneAction::Register(true))
    }

    /// Post the null-scene registration without destroying the model or its pose.
    pub fn queue_model_scene_exit(&mut self, owner: u64) -> bool {
        self.queue_model_action(owner, SceneAction::Register(false))
    }

    /// Modulate the live model without overwriting its VisualState target.
    pub fn queue_model_opacity(&mut self, owner: u64, opacity: OpacityMessage) -> bool {
        self.queue_model_action(owner, SceneAction::Opacity(opacity))
    }

    /// Objects whose restored components name a material or geometry state.
    pub fn saved_look_owners(&mut self) -> Vec<u64> {
        self.world
            .query::<(&super::NativeObjectState, &Appearance)>()
            .iter(&self.world)
            .filter(|(_, look)| look.states() != [None; 2])
            .map(|(object, _)| object.guid)
            .collect()
    }

    /// Post the states that the Model and the VisualState already name, in this
    /// order. A restored name reaches the scene no other way: selecting it
    /// again is no change.
    pub fn queue_saved_look(&mut self, owner: u64) {
        let look = self
            .handle_for_guid(owner)
            .and_then(|handle| self.entity_for_handle(handle))
            .and_then(|entity| self.world.get::<Appearance>(entity));
        let [material, geometry] = look.map_or([None; 2], Appearance::states);
        if let Some(name) = material {
            self.queue_model_action(owner, SceneAction::Material(name));
        }
        if let Some(name) = geometry {
            self.queue_model_action(owner, SceneAction::Geometry(name));
        }
    }

    fn queue_model_action(&mut self, owner: u64, action: SceneAction) -> bool {
        let Some((handle, entity)) = self
            .handle_for_guid(owner)
            .and_then(|handle| Some((handle, self.entity_for_handle(handle)?)))
        else {
            return false;
        };
        if self.world.get::<ModelDrawState>(entity).is_none() {
            // The tree flag of a creation comes after its appearance, and a
            // saved tree can have no VisualState at all.
            if !self.get(handle).is_some_and(|object| object.spatial.tree) {
                return false;
            }
            let appearance = self.world.get::<Appearance>(entity).copied();
            let appearance = appearance.unwrap_or(Appearance::from_catalog(false, false));
            self.add_scene_node(handle, entity, &appearance);
            self.redrawn(owner);
        }
        self.material_messages
            .push_back(SceneMessage { entity, action });
        true
    }

    /// Deliver FIFO scene messages before advancing the current frame's weights.
    pub fn advance_material_blends(&mut self, seconds: f32) {
        self.touch_none();
        while let Some(message) = self.material_messages.pop_front() {
            let SceneAction::Blend {
                target,
                duration,
                reset,
            } = message.action
            else {
                if let SceneAction::Opacity(color) | SceneAction::Tint(color) = message.action {
                    self.deliver_color(
                        message.entity,
                        color,
                        matches!(message.action, SceneAction::Opacity(_)),
                    );
                    continue;
                }
                if matches!(
                    message.action,
                    SceneAction::Register(_)
                        | SceneAction::Visibility(_)
                        | SceneAction::Scratch(_)
                        | SceneAction::SuppressModel(_)
                ) {
                    if let SceneAction::Visibility(shown) = message.action {
                        if let Some(mut effect) =
                            self.world.get_mut::<super::effect::Effect>(message.entity)
                        {
                            effect.set_scene_hidden(!shown);
                        }
                    }
                    if let Some(mut draw) = self.world.get_mut::<ModelDrawState>(message.entity) {
                        match message.action {
                            SceneAction::Register(active) => draw.in_default_scene = active,
                            SceneAction::Scratch(enabled) => draw.set_scratch(enabled),
                            SceneAction::Visibility(shown) => draw.hidden = !shown,
                            SceneAction::SuppressModel(value) => draw.do_not_draw = value,
                            _ => unreachable!(),
                        }
                        // Re-entry revalidates the same node without replacing its model.
                        draw.revision = draw.revision.wrapping_add(1);
                    }
                    self.redrawn_entity(message.entity);
                    continue;
                }
                let mut drawables = self
                    .world
                    .query::<(&CatalogMaterials, &mut ModelDrawState)>();
                let Ok((variants, mut draw)) = drawables.get_mut(&mut self.world, message.entity)
                else {
                    continue;
                };
                match message.action {
                    SceneAction::Material(name) => {
                        // Replace the complete selection so a missing name on any
                        // mesh also releases its previous override.
                        draw.bound_materials = variants.overrides(name).cloned().collect();
                    }
                    SceneAction::Geometry(name) => {
                        let groups: Vec<_> = variants
                            .base_geometry
                            .iter()
                            .map(|base| {
                                variants
                                    .geometry
                                    .iter()
                                    .find(|v| {
                                        v.name == name && v.group == base.group && v.lod == base.lod
                                    })
                                    .unwrap_or(base)
                                    .clone()
                            })
                            .collect();
                        if groups.is_empty() {
                            continue;
                        }
                        draw.bound_geometry = groups;
                    }
                    SceneAction::Blend { .. }
                    | SceneAction::Scratch(_)
                    | SceneAction::Visibility(_)
                    | SceneAction::SuppressModel(_)
                    | SceneAction::Opacity(_)
                    | SceneAction::Tint(_)
                    | SceneAction::Register(_) => {
                        unreachable!()
                    }
                }
                draw.revision = draw.revision.wrapping_add(1);
                continue;
            };
            let Some(draw) = self.world.get::<ModelDrawState>(message.entity) else {
                continue;
            };
            let current = self
                .world
                .get::<MaterialBlend>(message.entity)
                .map(|blend| blend.weight)
                .or(draw.blend_weight);
            if let Some(current) = current.or(reset.then_some(0.)) {
                self.world
                    .entity_mut(message.entity)
                    .insert(MaterialBlend::new(target, duration, reset, current));
            }
        }
        self.advance_colors(seconds);
        self.follow_parent_fades();
        let mut completed = Vec::new();
        for (entity, mut blend, mut draw) in self
            .world
            .query::<(
                bevy_ecs::entity::Entity,
                &mut MaterialBlend,
                &mut ModelDrawState,
            )>()
            .iter_mut(&mut self.world)
        {
            blend.advance(seconds);
            draw.blend_weight = Some(blend.weight);
            draw.revision = draw.revision.wrapping_add(1);
            if blend.elapsed / blend.duration >= 0.98 {
                completed.push(entity);
            }
        }
        for entity in completed {
            self.world.entity_mut(entity).remove::<MaterialBlend>();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn same_default_material_still_restarts_the_city_hall_blend() {
        let default = 0x2ea8fb98;
        let mut state = Appearance::from_saved(Some(default), Some((0, u32::MAX)));
        let change = state.apply(Command::Material {
            name: default,
            duration: 0.,
            transition: true,
        });
        assert!(!change.material);
        assert_eq!(change.blend, Some((1., 0., true)));
        let mut blend = MaterialBlend::new(1., 0., true, 1.);
        assert_eq!(blend.weight, 0.);
        blend.advance(0.005);
        assert_eq!(blend.weight, 0.5);
        blend.advance(0.0049);
        assert_eq!(blend.weight, 1.);
    }

    #[test]
    fn geometry_and_opacity_publish_only_changes_to_the_existing_component() {
        let mut state = Appearance::from_saved(None, Some((0, 0xff123456)));
        assert!(state.apply(Command::Geometry(77)).geometry);
        assert!(!state.apply(Command::Geometry(77)).geometry);
        assert!(!state.apply(Command::Geometry(0)).geometry);
        assert_eq!(
            state
                .apply(Command::Opacity {
                    target: 0.5,
                    duration: 2.
                })
                .opacity,
            Some(2.)
        );
        assert_eq!(state.visual.unwrap().argb, 0x80123456);
        assert_eq!(
            state.apply(Command::Opacity {
                target: 0.5,
                duration: 3.
            }),
            Changes::default()
        );
    }
}
