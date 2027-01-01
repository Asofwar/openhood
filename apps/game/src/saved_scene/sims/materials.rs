//! Character color maps use the lot's mounted DDS and TONE resources.
use std::{collections::BTreeMap, sync::Arc, thread};

use anyhow::{ensure, Context, Result};
use oh_assets::game_character::drawn_layer;
use oh_dbpf::Tgi;
use oh_formats::{
    character_materials::{SkinRegion, Tone},
    types,
};
use oh_render::{
    character_material::{
        apply_hat, enlarge_plain_skin, prepare_skin_tone, ComposedMaterial, Compositor, Layer, Map,
        MaterialSlot, Recipe,
    },
    preview::{prepare_texture, wgpu, GpuMaterials, PreparedTexture, PreviewRenderer},
};
use oh_ui::character_material::CharacterPaint;
use oh_vfs::Vfs;

use super::{
    dresser::{is_full, settle},
    read, Gpu,
};

pub(super) struct Appearance {
    pub character: oh_assets::game_character::GameCharacter,
    pub materials: Vec<Material>,
    pub bytes: Arc<[u8]>,
}

#[derive(Clone)]
pub(super) struct Colors {
    pub maps: Vec<Arc<ComposedMaterial>>,
    pub slots: Vec<MaterialSlot>,
}

impl Colors {
    pub fn bind(
        &self,
        gpu: Gpu<'_>,
        renderer: &PreviewRenderer,
    ) -> Result<(GpuMaterials, Vec<Option<usize>>)> {
        renderer.bind_character_colors(gpu.0, &self.maps, &self.slots)
    }
}

/// What decides the colors of a Sim: the outfit, its data and its parts.
pub(super) type Outfit<'a> = (Tgi, &'a [u8], &'a [Material]);

#[derive(Copy, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct Material {
    pub part: Tgi,
    pub category: u32,
    pub diffuse: Option<Tgi>,
    pub overlay: Option<Tgi>,
}

fn image(vfs: &Vfs, key: Tgi) -> Result<PreparedTexture> {
    ensure!(key.type_id == types::DDS, "invalid Sim image {key}");
    prepare_texture(&read(vfs, key)?, false).with_context(|| format!("decode Sim DDS {key}"))
}

/// A material and the slot of its map.
type Bound = (Material, MaterialSlot);

/// The part of the skin that shows through a garment of this category.
fn region(category: u32) -> Option<SkinRegion> {
    match category {
        2 => Some(SkinRegion::Scalp),
        3 => Some(SkinRegion::Face),
        4..=7 => Some(SkinRegion::Body),
        _ => None,
    }
}

/// Divides materials, by their categories, into work for several threads.
/// Those over the same skin stay together, because its map is painted once.
fn shares(categories: impl Iterator<Item = u32>) -> Vec<Vec<usize>> {
    let mut shares: Vec<(Option<SkinRegion>, Vec<usize>)> = Vec::new();
    for (index, category) in categories.enumerate() {
        let region = region(category);
        let same = shares.iter_mut().find(|(r, _)| r.is_some() && *r == region);
        match same {
            Some((_, share)) => share.push(index),
            None => shares.push((region, vec![index])),
        }
    }
    shares.into_iter().map(|(_, share)| share).collect()
}

impl Appearance {
    fn skin(&self, vfs: &Vfs, tone: &Tone, region: SkinRegion) -> Result<PreparedTexture> {
        let appearance = &self.character.outfit.appearance;
        let position = appearance.skin_tone_position.unwrap_or_default();
        // The saved outfit uses the newer human species bit. TONE stores
        // the old human bit in its applicability field.
        let maps = tone
            .maps_for(region, appearance.age, appearance.gender, 0x10000)
            .with_context(|| format!("missing {region:?} skin maps"))?;
        let light = maps.keys[2].context("missing light skin detail")?;
        let dark = maps.keys[1].filter(|key| *key != light && position > 0.);
        let overlay = maps.keys[4].filter(|key| key.type_id == types::DDS);
        let mut base = prepare_skin_tone(
            &image(vfs, tone.ramp.context("missing skin shade ramp")?)?,
            &image(vfs, light)?,
            dark.map(|key| image(vfs, key)).transpose()?.as_ref(),
            overlay.map(|key| image(vfs, key)).transpose()?.as_ref(),
            position,
        )?;
        base = enlarge_plain_skin(base)?;
        CharacterPaint(vfs).paint_skin(&self.character, region, &mut base)?;
        Ok(base)
    }

    fn surface(
        &self,
        paint: &CharacterPaint<'_>,
        material: Material,
        coat: Option<&PreparedTexture>,
    ) -> Result<Option<PreparedTexture>> {
        let game = &self.character;
        let preset = game
            .materials
            .get(&material.part)
            .and_then(|list| list.first());
        let fabric = preset
            .map(|preset| paint.clothing_fabric(preset))
            .transpose()?
            .flatten();
        if let Some(hair) = game.human_hair(paint.0, material.part) {
            let mut base = paint.prepare_hair(&hair)?;
            if let Some(hat) = fabric {
                apply_hat(&mut base, &hat)?;
            }
            return Ok(Some(base));
        }
        if fabric.is_some() || !matches!(material.category, 47..=50 | 55) {
            return Ok(fabric);
        }
        paint.pet_surface(game, material.part, material.category, coat)
    }

    pub fn outfit(&self) -> Outfit<'_> {
        (self.character.outfit_key, &self.bytes, &self.materials)
    }

    /// The mesh parts that the hair program of the original draws.
    pub fn hair_parts(&self) -> Vec<usize> {
        let hair = |material: &Material| self.character.is_human_hair(material.part);
        let parts = self.materials.iter().enumerate();
        parts
            .filter(|(_, m)| hair(m))
            .map(|(index, _)| index)
            .collect()
    }

    /// Composes all maps or none, for a caller that waits for them. Maps that
    /// do not fit into the budget together are composed one after another.
    pub fn compose(&self, vfs: &Vfs, gpu: Gpu<'_>, compositor: &Compositor) -> Result<Colors> {
        match self.compose_together(vfs, gpu, compositor) {
            Err(error) if is_full(&error) => {
                // Frees the sources of the maps that were given up.
                settle(gpu)?;
                self.compose_each(vfs, gpu, compositor, &mut |outcome| {
                    settle(gpu)?;
                    outcome
                })
            }
            outcome => outcome,
        }
    }

    /// Each core takes a part of the maps, see [`shares`].
    fn compose_together(&self, vfs: &Vfs, gpu: Gpu<'_>, compositor: &Compositor) -> Result<Colors> {
        let (coat, tone) = self.base(vfs, &mut Err)?;
        let (bound, slots) = self.slots()?;
        let base = (tone.as_ref(), coat.as_ref());
        let run = |share: Vec<usize>| -> Result<Vec<_>> {
            // Error scopes belong to a thread, so the caller does not see this one.
            let validation = gpu.0.push_error_scope(wgpu::ErrorFilter::Validation);
            let paint = CharacterPaint(vfs);
            let mut skin = BTreeMap::new();
            let maps = share
                .into_iter()
                .map(|index| {
                    let gpu = (gpu.0, gpu.1, compositor);
                    let map = self.color((vfs, &paint), gpu, bound[index], base, &mut skin);
                    (index, map)
                })
                .collect();
            match pollster::block_on(validation.pop()) {
                Some(error) => Err(error).context("validate the maps of a Sim"),
                None => Ok(maps),
            }
        };
        let done = thread::scope(|scope| {
            let shares = shares(bound.iter().map(|(material, _)| material.category));
            let work: Vec<_> = shares
                .into_iter()
                .map(|share| scope.spawn(|| run(share)))
                .collect();
            let done = work.into_iter().map(|work| match work.join() {
                Ok(maps) => maps,
                Err(panic) => std::panic::resume_unwind(panic),
            });
            done.collect::<Result<Vec<_>>>()
        })?;
        let mut maps: Vec<_> = done.into_iter().flatten().collect();
        maps.sort_by_key(|(index, _)| *index);
        let maps = maps.into_iter().map(|(_, map)| map);
        let maps = maps.collect::<Result<Vec<_>>>()?;
        Ok(Colors {
            maps: maps.into_iter().flatten().map(Arc::new).collect(),
            slots,
        })
    }

    /// Composes one map after another. `step` sees the outcome of each and
    /// either ends the work or, by returning `Ok`, goes on without that map.
    pub fn compose_each(
        &self,
        vfs: &Vfs,
        (device, queue): Gpu<'_>,
        compositor: &Compositor,
        step: &mut dyn FnMut(Result<()>) -> Result<()>,
    ) -> Result<Colors> {
        let (coat, tone) = self.base(vfs, &mut |error| step(Err(error)))?;
        let (bound, slots) = self.slots()?;
        let paint = CharacterPaint(vfs);
        let mut skin = BTreeMap::new();
        let mut colors = Vec::new();
        for item in bound {
            let color = self.color(
                (vfs, &paint),
                (device, queue, compositor),
                item,
                (tone.as_ref(), coat.as_ref()),
                &mut skin,
            );
            step(match color {
                Ok(color) => {
                    colors.extend(color.map(Arc::new));
                    Ok(())
                }
                Err(error) => Err(error),
            })?;
        }
        Ok(Colors {
            maps: colors,
            slots,
        })
    }

    /// The coat and the skin tone, on which the maps are based. `attempt`
    /// either ends the work or goes on without the one that failed.
    fn base(
        &self,
        vfs: &Vfs,
        attempt: &mut dyn FnMut(anyhow::Error) -> Result<()>,
    ) -> Result<(Option<PreparedTexture>, Option<Tone>)> {
        let appearance = &self.character.outfit.appearance;
        let paint = CharacterPaint(vfs);
        let mut warnings = Vec::new();
        let coat = match paint.prepare_pelt(&self.character, &mut warnings) {
            Ok(coat) => coat,
            Err(error) => {
                attempt(error)?;
                None
            }
        };
        for warning in warnings {
            eprintln!("Saved Sim outfit {}: {warning}", self.character.outfit_key);
        }
        let tone = if matches!(appearance.species, Some(0x100 | 0x10000)) {
            match self.character.skin_tone(vfs) {
                Ok(tone) => tone,
                Err(error) => {
                    attempt(error)?;
                    None
                }
            }
        } else {
            None
        };
        Ok((coat, tone))
    }

    /// Each different material with its slot, and the slot of every mesh part.
    fn slots(&self) -> Result<(Vec<Bound>, Vec<MaterialSlot>)> {
        let mut each = Vec::new();
        let mut slots = Vec::with_capacity(self.materials.len());
        let mut bound = BTreeMap::new();
        for &material in &self.materials {
            if let Some(&slot) = bound.get(&material) {
                slots.push(slot);
                continue;
            }
            let slot = MaterialSlot {
                part: material.part,
                variant: Some(u16::try_from(slots.len())?),
                map: Map::Color,
            };
            bound.insert(material, slot);
            slots.push(slot);
            each.push((material, slot));
        }
        Ok((each, slots))
    }

    /// The map of one material, or none if nothing covers its part.
    fn color(
        &self,
        (vfs, paint): (&Vfs, &CharacterPaint<'_>),
        (device, queue, compositor): (&wgpu::Device, &wgpu::Queue, &Compositor),
        (material, slot): Bound,
        (tone, coat): (Option<&Tone>, Option<&PreparedTexture>),
        skin: &mut BTreeMap<SkinRegion, PreparedTexture>,
    ) -> Result<Option<ComposedMaterial>> {
        let region = region(material.category);
        let skin_map = match region.zip(tone) {
            Some((region, tone)) => {
                if let std::collections::btree_map::Entry::Vacant(entry) = skin.entry(region) {
                    entry.insert(self.skin(vfs, tone, region)?);
                }
                skin.get(&region)
            }
            None => None,
        };
        let surface = self.surface(paint, material, coat)?;
        // GEOM defaults would cover face detail and tint bare feet. A
        // skin atlas takes overlays only from the matched CAS preset.
        let use_direct = surface.is_none()
            && (skin_map.is_none()
                || self
                    .character
                    .materials
                    .get(&material.part)
                    .and_then(|list| list.first())
                    .is_some_and(|preset| preset.texture("Multiplier").is_some()));
        let diffuse = material
            .diffuse
            .filter(|_| use_direct)
            .map(|key| image(vfs, key))
            .transpose()?;
        let top = surface.as_ref().or(diffuse.as_ref());
        let Some(base) = skin_map.or(top) else {
            return Ok(None);
        };
        let overlay = material
            .overlay
            .filter(|key| use_direct && Some(*key) != material.diffuse)
            .and_then(|key| drawn_layer(vfs, key))
            .map(|key| image(vfs, key))
            .transpose()?;
        let hair = self
            .character
            .scalp_hair(vfs)
            .filter(|_| region == Some(SkinRegion::Scalp))
            .map(|hair| paint.prepare_hair(&hair))
            .collect::<Result<Vec<_>>>()?;
        let layers: Vec<_> = [top.filter(|_| skin_map.is_some()), overlay.as_ref()]
            .into_iter()
            .flatten()
            .chain(&hair)
            .map(|map| Layer {
                image: Some(map),
                mask: None,
                opacity: 1.,
            })
            .collect();
        let recipe = Recipe {
            slot,
            base,
            layers: &layers,
        };
        let map = if skin_map.is_some() {
            compositor.compose_skin(device, queue, &recipe)
        } else {
            compositor.compose(device, queue, &recipe)
        };
        map.map(Some)
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn materials_over_the_same_skin_stay_together_and_all_others_apart() {
        // Body, face twice, shoes, scalp and three parts without skin.
        let shares = super::shares([5, 3, 3, 7, 2, 1, 14, 1].into_iter());
        assert_eq!(
            shares,
            [vec![0, 3], vec![1, 2], vec![4], vec![5], vec![6], vec![7]]
        );
    }
}
