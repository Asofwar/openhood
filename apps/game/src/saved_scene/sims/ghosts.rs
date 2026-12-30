//! The scene material of ghosts and holograms. The kinds and their colors are
//! those of the installed game, the same that the portraits use.
use super::*;
use oh_formats::{audio_tuning::name_hash, types};
use oh_render::preview::{prepare_texture, GhostMaterial, GhostSurface, GpuImage};
use oh_scriptcore::thumbnail_frame::ghost;
use std::{collections::btree_map::Entry, sync::OnceLock, time::Instant};

/// How the scripts show a Sim in one frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Look {
    pub opacity: f32,
    /// The type of the ghost, then its age, gender and species.
    pub ghost: [u32; 2],
    /// Scaled game time, which stands still while paused.
    pub shader_seconds: f32,
    /// The bits of `SimActorV7::occult`.
    pub occult: u32,
}

impl Look {
    pub fn living(opacity: f32) -> Self {
        Self {
            opacity,
            ghost: [0; 2],
            shader_seconds: 0.,
            occult: 0,
        }
    }
}

/// The ghost surface that replaces a Sim shader. Every other shader, like that
/// of a pet's face, stays what it is.
pub(super) fn surface(shader: u32) -> Option<GhostSurface> {
    /// The only body shader whose name is not known.
    const UNNAMED_BODY: u32 = 0x5388_1019;
    let is = |names: &[&str]| names.iter().any(|name| name_hash(name) == shader);
    if shader == UNNAMED_BODY
        || is(&[
            "SimRobot",
            "SimSkin",
            "SimSkinThumbnail",
            "CasSkin",
            "CASSkinSinglePass",
        ])
    {
        Some(GhostSurface::Body)
    } else if is(&["SimEyes", "SimGlass", "CasSimEyes"]) {
        Some(GhostSurface::Eyes)
    } else if is(&["SimHair", "SimEyelashes", "CasSimHair", "CasSimHairSimple"]) {
        Some(GhostSurface::Hair)
    } else if is(&["SimPetFur"]) {
        Some(GhostSurface::Fur)
    } else if is(&["SimHorse"]) {
        Some(GhostSurface::Horse)
    } else {
        None
    }
}

/// The lift of the height and its scale over fur, both by the age and species.
fn height(age_gender_species: u32) -> [f32; 2] {
    let age = age_gender_species & 0x7f;
    let baby = f32::from(u8::from(age == 1));
    let small = age < 0x20;
    let scale = match age_gender_species & 0xcf00 {
        0x300 | 0x400 | 0x500 | 0x700 if small => 10.,
        0x500 => 6.,
        0x300 | 0x400 | 0x700 => 3.,
        _ => 1.,
    };
    [baby, scale]
}

fn material(palette: &ghost::Material, age_gender_species: u32) -> GhostMaterial {
    let rgb = |[r, g, b, _]: [f32; 4]| [r, g, b];
    let [lift, fur_scale] = height(age_gender_species);
    GhostMaterial {
        colors: palette.colors.map(rgb),
        filter: palette.filter,
        noise: palette.noise,
        filter_color: rgb(palette.tint),
        lift,
        fur_scale,
    }
}

/// The palettes and noise images of the ghosts seen on this lot.
#[derive(Default)]
pub(super) struct Palettes(BTreeMap<u32, Option<(ghost::Material, GpuImage)>>);

impl Palettes {
    /// The palette of a ghost type, none for the living.
    pub fn get(
        &mut self,
        kind: u32,
        vfs: &Vfs,
        gpu: Gpu<'_>,
        preview: &PreviewRenderer,
    ) -> Option<&(ghost::Material, GpuImage)> {
        if kind == 0 {
            return None;
        }
        let palette = match self.0.entry(kind) {
            Entry::Occupied(known) => known.into_mut(),
            Entry::Vacant(place) => place.insert(match load(kind, vfs, gpu, preview) {
                Ok(palette) => Some(palette),
                Err(error) => {
                    let _ = writeln!(
                        io::stdout().lock(),
                        "BOOT_STAGE\tGhost type {kind} keeps the look of the living: {error:#}"
                    );
                    None
                }
            }),
        };
        palette.as_ref()
    }
}

impl Actor {
    /// Gives the mesh the look of this ghost, or its own look back.
    pub(super) fn dress(
        &self,
        device: &wgpu::Device,
        mesh: &mut GpuMesh,
        palette: Option<&(ghost::Material, GpuImage)>,
    ) {
        let Some((palette, noise)) = palette else {
            return mesh.clear_ghost();
        };
        let parts: Vec<_> = self
            .shaders
            .iter()
            .enumerate()
            .filter_map(|(part, &shader)| Some((part, surface(shader)?)))
            .collect();
        let material = material(palette, self.ghost[1]);
        mesh.set_ghost(device, material, noise, &parts, Some(&self.skin));
    }
}

fn load(
    kind: u32,
    vfs: &Vfs,
    gpu: Gpu<'_>,
    preview: &PreviewRenderer,
) -> Result<(ghost::Material, GpuImage)> {
    let palette = ghost::material(u16::try_from(kind).context("unknown ghost type")?)?;
    let key = Tgi {
        type_id: types::DDS,
        group: 0,
        instance: palette.image,
    };
    let noise = prepare_texture(&read(vfs, key)?, false)?;
    Ok((palette, preview.upload_ghost_noise(gpu.0, gpu.1, &noise)))
}

/// Seconds that go on while the game is paused.
pub(super) fn real_seconds() -> f32 {
    static START: OnceLock<Instant> = OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_secs_f32()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_listed_shaders_turn_into_ghost_surfaces() {
        let of = |name: &str| surface(name_hash(name));
        for (name, expected) in [
            ("simSkin", Some(GhostSurface::Body)),
            ("SimRobot", Some(GhostSurface::Body)),
            ("SimEyes", Some(GhostSurface::Eyes)),
            ("SimGlass", Some(GhostSurface::Eyes)),
            ("SimHair", Some(GhostSurface::Hair)),
            ("SimEyelashes", Some(GhostSurface::Hair)),
            ("SimPetFur", Some(GhostSurface::Fur)),
            ("SimHorse", Some(GhostSurface::Horse)),
            ("SimPetFace", None),
            ("Phong", None),
        ] {
            assert_eq!(of(name), expected, "{name}");
        }
        assert_eq!(surface(0x5388_1019), Some(GhostSurface::Body));
        assert_eq!(surface(0), None);
    }

    #[test]
    fn babies_are_lifted_and_the_coat_of_small_animals_fades_in_faster() {
        for (state, expected) in [
            (0x2020, [0., 1.]),
            (0x2001, [1., 1.]),
            (0x0220, [0., 1.]),
            (0x0320, [0., 3.]),
            (0x0420, [0., 3.]),
            (0x0520, [0., 6.]),
            (0x0504, [0., 10.]),
            (0x0304, [0., 10.]),
        ] {
            assert_eq!(height(state), expected, "{state:#x}");
        }
    }
}
