//! Character color maps use the lot's mounted DDS and TONE resources.
use std::{collections::BTreeMap, sync::Arc};

use anyhow::{ensure, Context, Result};
use oh_dbpf::Tgi;
use oh_formats::{
    character_materials::{SkinRegion, Tone},
    types,
};
use oh_render::{
    character_material::{
        apply_hat, prepare_skin_tone, ComposedMaterial, Compositor, Layer, Map, MaterialSlot,
        Recipe,
    },
    preview::{prepare_texture, GpuMaterials, PreparedTexture, PreviewRenderer},
};
use oh_ui::character_material::CharacterPaint;
use oh_vfs::Vfs;

use super::{read, Gpu};

pub(super) struct Appearance {
    pub character: oh_assets::game_character::GameCharacter,
    pub materials: Vec<Material>,
    pub bytes: Arc<[u8]>,
}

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
        if region == SkinRegion::Face {
            CharacterPaint(vfs).paint_face(&self.character, &mut base)?;
        }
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

    /// The mesh parts that the hair program of the original draws.
    pub fn hair_parts(&self) -> Vec<usize> {
        let hair = |material: &Material| self.character.is_human_hair(material.part);
        let parts = self.materials.iter().enumerate();
        parts
            .filter(|(_, m)| hair(m))
            .map(|(index, _)| index)
            .collect()
    }

    pub fn upload(
        &self,
        vfs: &Vfs,
        gpu: Gpu<'_>,
        renderer: &PreviewRenderer,
        compositor: &Compositor,
    ) -> Result<(GpuMaterials, Vec<Option<usize>>)> {
        self.compose(vfs, gpu, compositor)?.bind(gpu, renderer)
    }

    pub fn compose(
        &self,
        vfs: &Vfs,
        (device, queue): Gpu<'_>,
        compositor: &Compositor,
    ) -> Result<Colors> {
        let appearance = &self.character.outfit.appearance;
        let paint = CharacterPaint(vfs);
        let mut warnings = Vec::new();
        let coat = paint.prepare_pelt(&self.character, &mut warnings)?;
        for warning in warnings {
            eprintln!("Saved Sim outfit {}: {warning}", self.character.outfit_key);
        }
        let tone = if matches!(appearance.species, Some(0x100 | 0x10000)) {
            self.character.skin_tone(vfs)?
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
            let region = match material.category {
                2 => Some(SkinRegion::Scalp),
                3 => Some(SkinRegion::Face),
                4..=7 => Some(SkinRegion::Body),
                _ => None,
            };
            let skin_map = match region.zip(tone.as_ref()) {
                Some((region, tone)) => {
                    if let std::collections::btree_map::Entry::Vacant(entry) = skin.entry(region) {
                        entry.insert(self.skin(vfs, tone, region)?);
                    }
                    skin.get(&region)
                }
                None => None,
            };
            let surface = self.surface(&paint, material, coat.as_ref())?;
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
                continue;
            };
            let overlay = material
                .overlay
                .filter(|key| use_direct && Some(*key) != material.diffuse)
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
            let color = compositor.compose(
                device,
                queue,
                &Recipe {
                    slot,
                    base,
                    layers: &layers,
                },
            )?;
            colors.push(Arc::new(color));
        }
        Ok(Colors {
            maps: colors,
            slots,
        })
    }
}
