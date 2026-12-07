use anyhow::Result;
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

/// Owns the ECS state of one independently authored lot.
#[derive(Default)]
pub struct LotScene {
    world: World,
    root: Option<Entity>,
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

    /// Borrows the ECS state for read-only inspection.
    pub fn world(&self) -> &World {
        &self.world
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
        }
    }
}
