//! Character color maps use the lot's mounted DDS and TONE resources.
use std::{collections::BTreeMap, sync::Arc};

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

use super::{read, Gpu};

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

    /// Composes all maps or none.
    pub fn compose(&self, vfs: &Vfs, gpu: Gpu<'_>, compositor: &Compositor) -> Result<Colors> {
        self.compose_each(vfs, gpu, compositor, &mut |outcome| outcome)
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
        let mut attempt = |error| step(Err(error));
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
        let mut skin = BTreeMap::new();
        let mut colors = Vec::new();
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
            let color = self.color(
                (vfs, &paint),
                (device, queue, compositor),
                (material, slot),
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

    /// The map of one material, or none if nothing covers its part.
    fn color(
        &self,
        (vfs, paint): (&Vfs, &CharacterPaint<'_>),
        (device, queue, compositor): (&wgpu::Device, &wgpu::Queue, &Compositor),
        (material, slot): (Material, MaterialSlot),
        (tone, coat): (Option<&Tone>, Option<&PreparedTexture>),
        skin: &mut BTreeMap<SkinRegion, PreparedTexture>,
    ) -> Result<Option<ComposedMaterial>> {
        let region = match material.category {
            2 => Some(SkinRegion::Scalp),
            3 => Some(SkinRegion::Face),
            4..=7 => Some(SkinRegion::Body),
            _ => None,
        };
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
