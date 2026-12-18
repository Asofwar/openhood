//! Saved foundation groups expand into authored post meshes. A single
//! group-level material change updates all post placements in the viewer.

use anyhow::{ensure, Context, Result};
use oh_dbpf::{Package, Tgi};
use oh_formats::{
    character_materials::Recipe,
    lot::{self, stilts},
    objd, types,
};
use oh_vfs::Vfs;
use oh_world::lot::{AssetKey, LotSpec, ObjectSpec};
use std::collections::BTreeMap;

use super::ObjectAppearance;

#[derive(Default)]
pub(in crate::lot_data) struct Set {
    groups: Vec<(stilts::Group, Tgi, Option<Tgi>)>,
    recipes: BTreeMap<Tgi, Recipe>,
}

pub(super) fn read(
    package: &Package,
    owner: Tgi,
    keys: &BTreeMap<u16, Tgi>,
    recipe: impl Fn(u16) -> Option<(Tgi, Recipe)>,
) -> Result<Set> {
    let mut data = Set::default();
    let key = lot::companion_key(owner, stilts::TYPE);
    let Some(source) = package
        .entries()
        .iter()
        .find(|e| e.tgi == key && e.has_stream())
    else {
        return Ok(data);
    };
    for group in stilts::parse(&package.read(source)?)? {
        let product = *keys
            .get(&group.style[0])
            .context("missing foundation catalog key")?;
        let diffuse = recipe(group.style[1]).map(|(key, program)| {
            data.recipes.entry(key).or_insert(program);
            key
        });
        data.groups.push((group, product, diffuse));
    }
    Ok(data)
}

fn model(vfs: &Vfs, product: Tgi) -> Result<(Tgi, f32)> {
    let source = vfs.get(&product).context("missing foundation product")?;
    let proxy = objd::build::stilt_proxy(&vfs.read(&source)?)?;
    let source = vfs.get(&proxy).context("missing foundation proxy")?;
    let data = vfs.read(&source)?;
    let model = objd::parse_vpxy(&data)?
        .into_iter()
        .filter(|key| matches!(key.type_id, types::MODL | types::MLOD) && vfs.get(key).is_some())
        .min_by_key(|key| key.type_id != types::MODL)
        .context("missing foundation model")?;
    // Some meshes include a negative skirt that continues below the terrain.
    // Scale from the authored origin to the top, preserving that skirt.
    let height = objd::parse_vpxy_bounds(&data)?[1][1];
    ensure!(
        height.is_finite() && height > 0.,
        "invalid post model height"
    );
    Ok((model, height))
}

impl Set {
    pub(in crate::lot_data) fn apply(
        self,
        spec: &mut LotSpec,
        vfs: &Vfs,
        appearance: &mut ObjectAppearance,
    ) -> Vec<String> {
        let mut issues = Vec::new();
        if self.groups.is_empty() {
            return issues;
        }
        let mut previous = spec
            .objects
            .iter()
            .map(|o| o.id)
            .chain(appearance.native_ids.keys().copied())
            .max()
            .unwrap_or_default();
        for (group, product, diffuse) in self.groups {
            let (mesh, height) = match model(vfs, product) {
                Ok(pair) => pair,
                Err(error) => {
                    issues.push(format!("Stilt group {}: {error:#}", group.id));
                    continue;
                }
            };
            let Some(level) = spec.levels.iter().min_by(|a, b| {
                (group.top - a.elevation)
                    .abs()
                    .total_cmp(&(group.top - b.elevation).abs())
            }) else {
                continue;
            };
            for post in group.posts {
                let Some(id) = previous.checked_add(1) else {
                    issues.push("No remaining placement identifiers for foundation posts".into());
                    break;
                };
                let [x, y, z] = post.position;
                let bottom = y.min(group.top - 0.5);
                let scale = (group.top - bottom) / height;
                if !(scale > 0. && scale.is_finite()) {
                    issues.push(format!("Invalid foundation height for post {}", post.id));
                    continue;
                }
                previous = id;
                spec.objects.push(ObjectSpec {
                    id,
                    level: level.id,
                    room: None,
                    model: AssetKey(mesh),
                    position: [x, bottom - level.elevation, z],
                    yaw: post.yaw,
                    tilt: None,
                    scale: 1.,
                });
                appearance.stilt_parts.insert(id, group.id);
                appearance.stilt_scale.insert(id, scale);
                if let Some(diffuse) = diffuse {
                    appearance.diffuse.insert(id, diffuse);
                }
            }
        }
        for (key, program) in self.recipes {
            appearance.recipes.entry(key).or_insert(program);
        }
        issues
    }
}
