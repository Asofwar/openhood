use std::collections::BTreeMap;

use anyhow::{ensure, Context, Result};
use bevy_ecs::{component::Component, entity::Entity, world::World};

mod spec;
pub use spec::{
    AssetKey, Axis, FloorSpec, GridRect, LevelSpec, LotSpec, MaterialSpec, ObjectSpec, Opening,
    RoofShape, RoofSpec, RoomSpec, TerrainLayer, TerrainSpec, WallSpec,
};

/// The lot root's grid, terrain, materials, and floor elevations.
#[derive(Component)]
pub struct Lot {
    pub size: [u32; 2],
    pub cell_size: f32,
    pub terrain: TerrainSpec,
    pub materials: Vec<MaterialSpec>,
    pub levels: Vec<LevelSpec>,
}

/// Render snapshot of a live character. Skin matrices are in world coordinates.
#[derive(Component)]
pub struct CharacterFrame {
    pub id: u32,
    pub tick: u64,
    pub level: u32,
    pub position: [f32; 3],
    pub palette: Vec<[f32; 16]>,
}

/// Owns the ECS state of one independently authored lot.
#[derive(Default)]
pub struct LotScene {
    world: World,
    root: Option<Entity>,
    characters: BTreeMap<u32, Entity>,
}

impl LotScene {
    /// Parses, validates and replaces the current lot.
    pub fn replace_json(&mut self, input: &[u8]) -> Result<()> {
        let spec = LotSpec::from_json(input)?;
        *self = Self::build(spec);
        Ok(())
    }

    /// Validates an in-memory lot before changing the open scene.
    pub fn replace(&mut self, mut spec: LotSpec) -> Result<()> {
        spec.validate()?;
        spec.sort_by_id();
        *self = Self::build(spec);
        Ok(())
    }

    /// Replaces the lot under its characters, which keep their last frames.
    /// Their levels move by `lift`, the storeys added below the lowest one.
    pub fn replace_building(&mut self, mut spec: LotSpec, lift: i32) -> Result<()> {
        spec.validate()?;
        spec.sort_by_id();
        let levels: Vec<_> = spec.levels.iter().map(|level| level.id).collect();
        let mut old = std::mem::replace(self, Self::build(spec));
        for (id, entity) in std::mem::take(&mut old.characters) {
            let Some(mut frame) = old.world.entity_mut(entity).take::<CharacterFrame>() else {
                continue;
            };
            let Some(level) = frame.level.checked_add_signed(lift) else {
                continue;
            };
            if levels.contains(&level) || (levels.is_empty() && level == 0) {
                frame.level = level;
                self.characters.insert(id, self.world.spawn(frame).id());
            }
        }
        Ok(())
    }

    /// Borrows the ECS state for read-only inspection.
    pub fn world(&self) -> &World {
        &self.world
    }

    /// An opening edit keeps the lot root, terrain and actors alive.
    pub fn update_wall_openings(&mut self, walls: &[WallSpec]) {
        let rows: BTreeMap<_, _> = walls
            .iter()
            .map(|wall| ((wall.level, wall.id), &wall.openings))
            .collect();
        for mut wall in self
            .world
            .query::<&mut WallSpec>()
            .iter_mut(&mut self.world)
        {
            if let Some(holes) = rows.get(&(wall.level, wall.id)) {
                wall.openings.clone_from(holes);
            }
        }
    }

    /// Despawn materialized structures and saved furniture only. Character
    /// frames and the underlying lot survive a bulldoze operation.
    pub fn clear_building(&mut self) -> LevelSpec {
        use bevy_ecs::query::{Or, With};
        type Structure = Or<(
            With<WallSpec>,
            With<FloorSpec>,
            With<RoofSpec>,
            With<RoomSpec>,
            With<ObjectSpec>,
        )>;
        let entities: Vec<_> = self
            .world
            .query_filtered::<Entity, Structure>()
            .iter(&self.world)
            .collect();
        for entity in entities {
            self.world.despawn(entity);
        }
        let ground = LevelSpec {
            id: 0,
            elevation: 0.,
        };
        if let Some(mut lot) = self.root.and_then(|root| self.world.get_mut::<Lot>(root)) {
            lot.terrain.layers.clear();
            lot.levels.clear();
            lot.levels.push(ground);
        }
        for mut actor in self
            .world
            .query::<&mut CharacterFrame>()
            .iter_mut(&mut self.world)
        {
            actor.level = ground.id;
        }
        ground
    }

    /// Update the ground lattice without replacing the level or its actors.
    pub fn set_ground_heights(&mut self, size: [u32; 2], heights: &[f32]) -> Result<()> {
        let mut lot = self
            .root
            .and_then(|root| self.world.get_mut::<Lot>(root))
            .context("no open lot")?;
        ensure!(
            lot.size == size
                && heights.len() == lot.terrain.heights.len()
                && heights.iter().all(|v| v.is_finite()),
            "invalid ground update"
        );
        lot.terrain.heights.copy_from_slice(heights);
        Ok(())
    }

    /// Publishes one character snapshot atomically. A later interpolation of the same tick is allowed.
    pub fn publish_character(&mut self, frame: CharacterFrame) -> Result<()> {
        let lot = self
            .root
            .and_then(|root| self.world.get::<Lot>(root))
            .context("no open lot")?;
        let valid_level = if lot.levels.is_empty() {
            frame.level == 0
        } else {
            lot.levels.iter().any(|level| level.id == frame.level)
        };
        ensure!(
            frame.id > 0
                && valid_level
                && !frame.palette.is_empty()
                && frame
                    .position
                    .iter()
                    .chain(frame.palette.iter().flatten())
                    .all(|value| value.is_finite()),
            "invalid character snapshot"
        );
        if let Some(&entity) = self.characters.get(&frame.id) {
            let previous = self
                .world
                .get::<CharacterFrame>(entity)
                .context("missing character snapshot")?;
            ensure!(frame.tick >= previous.tick, "stale character snapshot");
            self.world.entity_mut(entity).insert(frame);
        } else {
            self.characters
                .insert(frame.id, self.world.spawn(frame).id());
        }
        Ok(())
    }

    /// Returns the published pose of a character by its stable actor ID.
    pub fn character(&self, id: u32) -> Option<&CharacterFrame> {
        self.world.get(*self.characters.get(&id)?)
    }

    /// Releases the last published pose when the actor leaves the lot.
    pub fn remove_character(&mut self, id: u32) {
        if let Some(entity) = self.characters.remove(&id) {
            self.world.despawn(entity);
        }
    }

    /// Exports the active scene with stable author IDs and no Bevy entity handles.
    pub fn snapshot(&mut self) -> Option<LotSpec> {
        let lot = self.world.get::<Lot>(self.root?)?;
        let mut snapshot = LotSpec {
            version: spec::VERSION,
            size: lot.size,
            cell_size: lot.cell_size,
            terrain: lot.terrain.clone(),
            materials: lot.materials.clone(),
            levels: lot.levels.clone(),
            rooms: vec![],
            walls: vec![],
            floors: vec![],
            roofs: vec![],
            objects: vec![],
        };
        snapshot.rooms = self.collect();
        snapshot.walls = self.collect();
        snapshot.floors = self.collect();
        snapshot.roofs = self.collect();
        snapshot.objects = self.collect();
        snapshot.sort_by_id();
        Some(snapshot)
    }

    fn collect<C: Component + Clone>(&mut self) -> Vec<C> {
        self.world
            .query::<&C>()
            .iter(&self.world)
            .cloned()
            .collect()
    }

    fn build(spec: LotSpec) -> Self {
        let mut world = World::new();
        let root = world
            .spawn(Lot {
                size: spec.size,
                cell_size: spec.cell_size,
                terrain: spec.terrain,
                materials: spec.materials,
                levels: spec.levels,
            })
            .id();
        world.spawn_batch(spec.rooms.into_iter().map(|room| (room,)));
        world.spawn_batch(spec.walls.into_iter().map(|wall| (wall,)));
        world.spawn_batch(spec.floors.into_iter().map(|floor| (floor,)));
        world.spawn_batch(spec.roofs.into_iter().map(|roof| (roof,)));
        world.spawn_batch(spec.objects.into_iter().map(|object| (object,)));
        Self {
            world,
            root: Some(root),
            characters: BTreeMap::new(),
        }
    }
}
