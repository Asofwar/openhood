use std::collections::{BTreeMap, BTreeSet};

use anyhow::Result;
use glam::Vec2;
use oh_dbpf::{Package, Tgi};
use oh_formats::lot::{room_grid::RoomGrid, HeightGrid};
use oh_vfs::Vfs;
use oh_world::lot_detail::Status;

use super::{atlas::{self, Run, WallMap}, paint, profile::{self, RoofProfiles, SolverPoint, WallBand}, ray::{self, RayFloor}, WallSources};

pub(in crate::lot_data) struct ExteriorAo {
    maps: BTreeMap<i32, WallMap>,
    uploaded: BTreeSet<i32>,
    empty: BTreeSet<i32>,
}

impl ExteriorAo {
    pub(in crate::lot_data) fn maps(&self) -> impl Iterator<Item=(i32,&WallMap)> {
        self.maps.iter().map(|(&level, map)| (level, map))
    }

    pub(in crate::lot_data) fn mark_uploaded(&mut self, level: i32) {
        if self.maps.contains_key(&level) { self.uploaded.insert(level); }
    }

    pub(in crate::lot_data) fn first_pass(&self, level: i32) -> Status {
        if self.empty.contains(&level) || self.uploaded.contains(&level) { Status::Complete } else { Status::Unknown }
    }
}

struct Level {
    runs: Vec<Run>,
    registered: BTreeSet<[i32;2]>,
    base: Option<f32>,
}

impl WallSources {
    fn layout(&self, grid: &RoomGrid<'_>, heights: &HeightGrid<'_>, layer: u32, level: i32, roofs:&RoofProfiles) -> Option<Level> {
        let mut cells = BTreeMap::new();
        let mut registered = BTreeSet::new();
        for side in self.sides.get(&level).into_iter().flatten() {
            let [x,z]=side.cell;
            if x<0 || z<0 || x as u32>=grid.size[0] || z as u32>=grid.size[1] { continue; }
            let ids = grid.cell(layer,x as u32,z as u32)?;
            if side.flags.is_some_and(|f| f.mask!=0) { registered.insert(side.cell); }
            if !side.sectors.iter().all(|&i| ids[i]==0) { continue; }
            let partition=side.flags?;
            if partition.mask == 0 {continue;}
            let direction = [[0,0],[2,2],[1,1],[3,3],[0,3],[2,1],[0,1],[2,3]].iter().position(|&s| s==side.sectors)?;
            let mut mask = partition.mask;
            if partition.attic && !ray::segment(side.cell,direction,1)?.into_iter().all(|p| roofs.covers(level,p)) {
                mask &= !1;
            }
            cells.insert((direction,x,z),mask);
        }
        Some(Level { runs: atlas::runs(cells,grid.size), base: ray::get_base_height(grid,heights,layer,registered.iter().copied()), registered })
    }

    pub(in crate::lot_data) fn solve_ao(&self, package:&Package, key:Tgi, vfs:&Vfs, grid:&RoomGrid<'_>, heights:&HeightGrid<'_>, lowest:i32) -> Result<ExteriorAo> {
        let roofs=RoofProfiles::read(package,key,vfs)?;
        let cfg=paint::Config::read(vfs)?;
        let mut ao=ExteriorAo { maps:BTreeMap::new(), uploaded:BTreeSet::new(), empty:BTreeSet::new() };
        let mut levels=BTreeMap::new();
        let mut ray_floors=Some(Vec::new());
        for layer in 0..grid.levels {
            let level=lowest+layer as i32;
            let Some(info)=self.layout(grid, heights, layer,level,&roofs) else {ray_floors=None; continue;};
            #[cfg(test)] eprintln!("wall layout {level} base {:?} runs {} registered {}",info.base,info.runs.len(),info.registered.len());
            if info.runs.is_empty() {ao.empty.insert(level);}
            let segments: Vec<_>= info.runs.iter().filter(|r| r.mask&1!=0).filter_map(|r|ray::segment(r.cell,r.direction,r.steps as usize)).collect();
            if !segments.is_empty() {
                if let (Some(floors),Some(base_height))=(&mut ray_floors,info.base) {
                    floors.push(RayFloor {base_height,segments});
                } else { ray_floors=None; }
            }
            levels.insert(level,info);
        }
        let Some(ray_floors)=ray_floors else {return Ok(ao);};
        let sample=|level:i32,point:[f32;2]|->Option<SolverPoint> {
            if level>=lowest+grid.levels as i32 {return Some(SolverPoint::Absent);}
            let layer=(level-lowest) as u32;
            let info=levels.get(&level)?;
            let [x,z]=point.map(|v| v.floor() as i32);
            let ids=grid.cell(layer,x.try_into().ok()?,z.try_into().ok()?)?;
            let elevation=profile::floor_height(heights,layer,point)?;
            if self.platform_levels.contains(&level) {return None;}
            if info.registered.contains(&[x,z]) || ids.iter().any(|&r|r!=0) {
                return Some(SolverPoint::Tile {origin:0., elevation, platform:false});
            }
            (Some(elevation)==info.base).then_some(SolverPoint::EmptyCell {solver_base:elevation})
        };
        for (&level,info) in &levels {
            if info.runs.is_empty() {continue;}
            let map=(|| {
                let mut map=WallMap::allocate(&info.runs)?;
                for (slot,run) in info.runs.iter().enumerate() {
                    let [a,b]=run.geometry().0.map(Vec2::from_array);
                    let midpoint=((a+b)*0.5).to_array();
                    let [floor, ceiling]=profile::floor_ceiling(sample(level,midpoint)?,sample(level+1,midpoint)?);
                    let band=WallBand::new(floor,ceiling,0.,run.mask&16!=0,&roofs.heights(midpoint,0.))?;
                    let pixels=paint::rectangle(run,&band,&roofs,&ray_floors,0.,&cfg)?;
                    map.write(slot,&pixels)?;
                }
                Some(map)
            })();
            if let Some(map)=map {ao.maps.insert(level,map);}
        }
        Ok(ao)
    }
}
