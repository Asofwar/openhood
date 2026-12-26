//! Initial geometry shared by stationary houseboat lots and world editor
//! plots. Only land samples the world's height map and has a rotated frame.
use oh_dbpf::Tgi;
use oh_formats::{
    lot::{self, floors, rooms},
    types,
};
use std::collections::BTreeMap;

pub(super) struct Deck {
    pub id: u64,
    pub origin: [f32; 3],
    pub size: [u32; 2],
    pub class: u32,
    pub subtype: u32,
}

fn words(values: impl IntoIterator<Item = u32>) -> Vec<u8> {
    values.into_iter().flat_map(u32::to_le_bytes).collect()
}

fn empty_keys() -> Vec<u8> {
    let mut table = 3u16.to_le_bytes().to_vec();
    table.push(0);
    table.extend(words([2]));
    for (ordinal, type_id) in [(0u16, 0xdeadu32), (1, 0)] {
        table.extend(words([type_id, 0]));
        table.extend(u64::from(type_id).to_le_bytes());
        table.extend(ordinal.to_le_bytes());
    }
    table.extend(words([0]));
    table
}

fn grid([x, z]: [u32; 2], layers: u32, stride: usize, fill: u8) -> Vec<u8> {
    let mut bytes = words([1, x, z, layers]);
    bytes.resize(bytes.len() + (x * z * layers) as usize * stride, fill);
    bytes
}

fn affine(origin: [f32; 3], heading: f32) -> [f32; 16] {
    let (s, c) = heading.sin_cos();
    [
        c, 0., -s, 0., 0., 1., 0., 0., s, 0., c, 0., origin[0], origin[1], origin[2], 1.,
    ]
}

impl Deck {
    fn key(&self, type_id: u32, group: u32) -> Tgi {
        Tgi {
            type_id,
            group,
            instance: self.id,
        }
    }

    fn description(&self, heading: f32, houseboat: bool) -> Vec<u8> {
        let mut bytes = 69u16.to_le_bytes().to_vec();
        // Three text IDs, empty internal name and date.
        bytes.extend([0; 24 + 4 + 8]);
        bytes.extend(self.origin.into_iter().flat_map(f32::to_le_bytes));
        bytes.extend(heading.to_le_bytes());
        bytes.extend(words(self.size));
        // Ground only, display level zero, no localized strings.
        bytes.extend(words([0, 0, 0, 0, 0, 0, 0, 0, 0]));
        bytes.extend(words([self.class, self.subtype, 0, 0, 0]));
        bytes.push(1);
        bytes.extend(0u64.to_le_bytes());
        bytes.push(0);
        bytes.extend(f32::MIN.to_le_bytes());
        bytes.push(u8::from(houseboat));
        bytes.extend(0u32.to_le_bytes());
        bytes.push(0);
        bytes
    }

    fn objects(&self, heading: f32) -> Vec<u8> {
        let mut bytes = words([20, 1, types::OBJK, 0, 1, types::VPXY, 0]);
        bytes.extend(self.origin.into_iter().flat_map(f32::to_le_bytes));
        bytes.extend(words([heading.to_bits(), 0, 0, u32::MAX, 4, 0, 0]));
        bytes
    }

    pub(super) fn routing_key(&self) -> Tgi {
        self.key(types::LOT_LOCATION, 0)
    }

    fn routing(&self, heading: f32) -> Vec<u8> {
        let [width, depth] = self.size;
        let mut place = words([8]);
        place.extend(self.id.to_le_bytes());
        place.extend(words([width, depth, 0, u32::MAX, 0, 0, 0]));
        place.extend([0; 3]);
        let [x, y, z] = self.origin;
        let (s, c) = heading.sin_cos();
        let offset = [-x * c + z * s, -y, -x * s - z * c];
        for matrix in [affine(offset, -heading), affine(self.origin, heading)] {
            place.extend(matrix.into_iter().flat_map(f32::to_le_bytes));
        }
        place.resize(207, 0);
        let bounds = [-0.5, -0.5, width as f32 + 0.5, depth as f32 + 0.5];
        place.extend(bounds.into_iter().flat_map(f32::to_le_bytes));
        place.extend(words([0, 0, 0]));
        let mut bytes = words([5, 2, 11, place.len() as u32]);
        bytes.extend(place);
        bytes.extend(words([10, 0])); // No boundary portal until docking.
        super::super::deck::ground_routing(&mut bytes);
        bytes
    }

    pub(super) fn resources(&self) -> BTreeMap<Tgi, Vec<u8>> {
        self.resources_at(0., None)
    }

    pub(super) fn ground_resources(&self, heading: f32, heights: &[f32]) -> BTreeMap<Tgi, Vec<u8>> {
        self.resources_at(heading, Some(heights))
    }

    fn resources_at(&self, heading: f32, heights: Option<&[f32]>) -> BTreeMap<Tgi, Vec<u8>> {
        let mut out = BTreeMap::new();
        let [width, depth] = self.size;
        let points = [width + 1, depth + 1];
        out.insert(
            self.key(types::LDES, 0),
            self.description(heading, heights.is_none()),
        );
        out.insert(self.key(types::LOT_OBJECTS, 0), self.objects(heading));
        // OBJN has its own ordinal namespace. Floor products in group zero
        // must never acquire the ordinals of objects added after creation.
        out.insert(
            self.key(types::LOT_KEYS, crate::saved_world_objects::LOT_KEYS_GROUP),
            empty_keys(),
        );
        out.insert(self.routing_key(), self.routing(heading));
        let mut ground = grid(points, 1, 4, 0);
        let mut terrain = words([1, points[0], points[1]]);
        if let Some(samples) = heights {
            for (cell, &height) in ground[16..].chunks_exact_mut(4).zip(samples) {
                cell.copy_from_slice(&height.to_le_bytes());
                terrain.extend((height - 1.).to_le_bytes());
            }
            // No houseboat material or platform belongs to a parcel of land.
            out.insert(self.key(types::LOT_KEYS, 0), empty_keys());
            out.insert(
                self.key(0x0553_ead4, 0x0093_d9d1),
                words([4, 0, 0, 0, 0, 0]),
            );
            out.insert(
                self.key(types::LOT_TERRAIN_LAYERS, 0),
                words([14, 0, 0, 0, 0]),
            );
            out.insert(floors::floor_pattern_key(self.id), grid(points, 1, 8, 0));
            // Ground is solid even without a floor finish. The low nibble
            // marks its four supporting sectors, as on a cleared parcel.
            out.insert(floors::floor_mask_key(self.id), grid(self.size, 1, 1, 0xff));
        } else {
            out.extend(super::super::deck::resources(self.id, self.size));
            terrain.resize(terrain.len() + (points[0] * points[1]) as usize * 4, 0);
        }
        out.insert(floors::height_grid_key(self.id), ground);
        out.insert(floors::terrain_grid_key(self.id), terrain);
        out.insert(
            floors::deck_foundation_key(self.id),
            grid(self.size, 1, 16, 0xff),
        );
        out.insert(floors::basement_mask_key(self.id), grid(self.size, 0, 1, 0));
        for definition in 0..4 {
            out.insert(
                rooms::definition_key(self.id, definition),
                grid(self.size, 1, 8, 0),
            );
        }
        let mut classes = 13u16.to_le_bytes().to_vec();
        classes.extend(words([0, 0]));
        out.insert(rooms::classification_key(self.id), classes);
        for group in [
            0x002e_7b01,
            0x002e_7b1a,
            0x002e_7b1c,
            0x002e_7b1d,
            crate::save_handles::WALL_QUERY_GRAPH_GROUP,
            0x002e_7b1f,
        ] {
            out.insert(
                self.key(types::LOT_WALL, group),
                words([1, 0, points[0], points[1], 0, 0, 0, 0, 0, 0]),
            );
        }
        for group in [
            0x002e_7e1d,
            0x00dd_33e4,
            0x002f_dacf,
            0x0082_079a,
            0x004b_faab,
        ] {
            out.insert(self.key(types::LOT_WALL_ATTRIBUTES, group), words([4, 0]));
        }
        for group in [0x003b_1255, 0x000d_2507] {
            out.insert(self.key(0x0553_ead4, group), words([4, 0, 0, 0, 0, 0]));
        }
        for group in [0x002e_7df7, 0x004b_e299, 0x0082_07aa, 0x00dd_3460] {
            out.insert(self.key(0xf12e_5e12, group), words([2, 0, 0, 0, 0, 0]));
        }
        out.insert(self.key(lot::MODULAR_STAIRS_TYPE, 0), words([6, 0, 0]));
        let mut roof = words([6, 0, 0, 0, 0]);
        roof.extend([0; 2]);
        roof.extend(words([0]));
        out.insert(self.key(types::LOT_ROOF, 0), roof);
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::route_search::{planner::portal_cost::PortalObject, world_portals::LotPortals};
    use anyhow::Context;

    #[test]
    fn demolition_keeps_boundary_portals_with_variants_and_discards_object_portals(
    ) -> anyhow::Result<()> {
        let deck = Deck {
            id: 9,
            origin: [18., 3., 74.],
            size: [5, 8],
            class: 0,
            subtype: 0,
        };
        // A saved lot ends its tables with two lists and three words. A new deck
        // leaves them out.
        let mut plain = deck.routing(0.);
        let end = 16 + u32::from_le_bytes(plain[12..16].try_into().unwrap()) as usize;
        plain.splice(end..end, [0; 20]);
        plain[12..16].copy_from_slice(&(end as u32 + 20 - 16).to_le_bytes());
        // An installed world has older records: version 5 without variants, and
        // up to version 9 a shorter one.
        for (version, size) in [(10, 102), (9, 98), (5, 90)] {
            let mut data = plain.clone();
            let end = 16 + u32::from_le_bytes(data[12..16].try_into().unwrap()) as usize;
            let mut portals = words([version, 2]);
            data[40..44].copy_from_slice(&3i32.to_le_bytes());
            data[end - 8..end - 4].copy_from_slice(&11u32.to_le_bytes());
            data[end - 4..end].copy_from_slice(&3u32.to_le_bytes());
            for (id, owner, count) in [
                (1u32, 0x0001_0002u64, 0u32),
                (2, 0x0003_1205, u32::from(version > 5)),
            ] {
                let mut portal = vec![0; size + 56 * count as usize];
                portal[..4].copy_from_slice(&id.to_le_bytes());
                portal[4..12].copy_from_slice(&owner.to_le_bytes());
                if version > 5 {
                    portal[size - 4..size].copy_from_slice(&count.to_le_bytes());
                }
                portals.extend(portal);
            }
            data[16..20].copy_from_slice(&(portals.len() as u32).to_le_bytes());
            data.splice(end..end + 8, portals);
            let cleaned = super::super::super::deck::clear_geometry(&data).unwrap();
            let routing = oh_formats::lot_routing::parse(&cleaned)?;
            assert_eq!(routing.placement().id(), 9);
            assert_eq!(routing.placement().main_entrance(), 3);
            assert_eq!(routing.placement().ground_material(), 11);
            assert!(!routing.placement().terrain_footprints_ready(0));
            assert_eq!(routing.placement().local_to_world([0.; 3]), deck.origin);
            let costs = routing.portal_costs()?;
            assert_eq!(costs.len(), 1);
            assert_eq!(costs[0].owner, 0x0003_1205);
            // Searches read the tables that name these records.
            let tables = LotPortals::read(&cleaned, false).unwrap();
            assert_eq!(tables.connectivity.front_doors, [-1; 2]);
            assert_eq!(routing.levels(&routing.geometry()?)?.len(), 1);
            assert!(super::super::super::deck::clear_geometry(&data[..end]).is_none());
        }
        Ok(())
    }

    /// Every lot of an installed world can lose its building.
    #[test]
    #[ignore = "requires OPENHOOD_GAME_DIR"]
    fn a_demolished_lot_of_an_installed_world_keeps_readable_tables() -> anyhow::Result<()> {
        let root = std::env::var_os("OPENHOOD_GAME_DIR").context("game")?;
        let world = "GameData/Shared/NonPackaged/Worlds/Sunset Valley.world";
        let package = oh_dbpf::Package::open(std::path::Path::new(&root).join(world))?;
        let entries = package.entries().iter();
        for entry in entries.filter(|entry| entry.tgi.type_id == types::LOT_LOCATION) {
            let bytes = package.read(entry)?;
            let old = LotPortals::read(&bytes, false).context("tables of the world")?;
            let cleared = super::super::super::deck::clear_geometry(&bytes).context("cleared")?;
            let tables = LotPortals::read(&cleared, false);
            let tables = tables.with_context(|| format!("tables of {}", entry.tgi))?;
            let [old, new] = [&old, &tables].map(|lot| &lot.connectivity);
            let edge = old.edge_count as usize;
            let owners = |portals: &[std::sync::Arc<PortalObject>]| -> Vec<u64> {
                portals.iter().map(|portal| portal.owner).collect()
            };
            assert_eq!(owners(&new.portal_list), owners(&old.portal_list[..edge]));
        }
        Ok(())
    }

    #[test]
    fn land_uses_the_sampled_grid_and_matching_rotated_frames() -> anyhow::Result<()> {
        let plot = Deck {
            id: 23,
            origin: [31., 4., 27.],
            size: [4, 6],
            class: 0,
            subtype: 2,
        };
        let heading = std::f32::consts::FRAC_PI_4;
        let data = plot.ground_resources(heading, &[0.25; 35]);
        let desc = lot::parse_description(&data[&plot.key(types::LDES, 0)])?;
        assert!(!desc.houseboat);
        assert_eq!(desc.heading, heading);
        let objects = lot::parse_placements(&data[&plot.key(types::LOT_OBJECTS, 0)])?;
        assert_eq!(objects.heading, heading);
        let frame = oh_formats::lot_routing::parse(&data[&plot.routing_key()])?.placement();
        let point = [2., 0.25, 3.];
        let result = frame.world_to_local(frame.local_to_world(point));
        for (a, b) in result.into_iter().zip(point) {
            assert!((a - b).abs() < 0.0001);
        }
        let grid = floors::HeightGrid::parse(&data[&floors::height_grid_key(plot.id)])?;
        assert_eq!(grid.vertex([2, 3], 0), Some(0.25));
        let mask = floors::FloorMask::parse(&data[&floors::floor_mask_key(plot.id)])?;
        assert_eq!(mask.sectors([0, 0], 0), Some(15));
        assert_eq!(mask.sectors([3, 5], 0), Some(15));
        let objects = plot.key(types::LOT_KEYS, crate::saved_world_objects::LOT_KEYS_GROUP);
        assert_eq!(lot::parse_key_table(&data[&objects])?.keys.len(), 2);
        assert_eq!(
            lot::parse_key_table(&data[&plot.key(types::LOT_KEYS, 0)])?
                .keys
                .len(),
            2
        );
        Ok(())
    }

    #[test]
    fn detached_deck_has_a_consistent_empty_resource_set() -> anyhow::Result<()> {
        let deck = Deck {
            id: 107,
            origin: [8., 5., 1032.],
            size: [5, 8],
            class: 1,
            subtype: 3,
        };
        let resources = deck.resources();
        let objects = deck.key(types::LOT_KEYS, crate::saved_world_objects::LOT_KEYS_GROUP);
        assert_eq!(lot::parse_key_table(&resources[&objects])?.keys.len(), 2);
        let desc = lot::parse_description(&resources[&deck.key(types::LDES, 0)])?;
        assert!(desc.houseboat && desc.build_buy_enabled);
        assert_eq!(
            (desc.class, desc.subtype, desc.dimensions),
            (1, Some(3), [5, 8])
        );
        let routing = oh_formats::lot_routing::parse(&resources[&deck.routing_key()])?;
        assert_eq!(routing.placement().id(), deck.id);
        assert_eq!(routing.placement().world_to_local(deck.origin), [0.; 3]);
        assert_eq!(routing.placement().local_bounds(), [-0.5, -0.5, 5.5, 8.5]);
        assert_eq!(routing.levels(&routing.geometry()?)?.len(), 1);
        assert!(routing.portal_costs()?.is_empty());
        assert_eq!(
            lot::parse_placements(&resources[&deck.key(types::LOT_OBJECTS, 0)])?.record_count,
            0
        );
        let graph = lot::parse_walls(
            &resources[&deck.key(types::LOT_WALL, crate::save_handles::WALL_QUERY_GRAPH_GROUP)],
        )?;
        assert!(graph.edges.is_empty());
        assert!(lot::parse_roof(&resources[&deck.key(types::LOT_ROOF, 0)])?
            .pieces
            .is_empty());
        let surface = floors::HeightGrid::parse(&resources[&floors::height_grid_key(deck.id)])?;
        assert_eq!(surface.dimensions(), [6, 9, 1]);
        assert_eq!(
            rooms::parse(&resources[&rooms::resource_key(deck.id)])?.room([4.9, 7.9], 0),
            Some(0)
        );
        Ok(())
    }
}
