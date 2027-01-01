//! Apply the prepared appearance to this draw only. The model's GEOM
//! shader distinguishes skin, eyes and cutout hair sharing a diffuse map.
use super::*;
use oh_render::preview::{prepare_texture, GhostSurface, PortraitProgram, PortraitSurface};
use oh_scriptcore::thumbnail_frame::ghost;
use oh_ui::lot_data::installed::portrait_lights;

#[cfg(test)]
mod installed;
mod programs;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Change {
    Ghost,
    Vampire,
    Genie,
    Werewolf,
    Alien,
}

fn change(state: u32) -> Option<Change> {
    [
        (16, Change::Ghost),
        (17, Change::Vampire),
        (19, Change::Genie),
        (20, Change::Werewolf),
        (18, Change::Alien),
    ]
    .into_iter()
    .find_map(|(bit, kind)| (state & (1 << bit) != 0).then_some(kind))
}

fn surface(change: Change, shader: u32) -> Option<PortraitSurface> {
    use PortraitSurface::*;
    let matches = |names: &[&str]| names.iter().any(|name| name_hash(name) == shader);
    if change == Change::Ghost {
        return Some(match ghosts::surface(shader)? {
            GhostSurface::Body => Ghost,
            GhostSurface::Horse => GhostHorse,
            GhostSurface::Fur => GhostFur,
            GhostSurface::Hair => GhostHair,
            GhostSurface::Eyes => GhostEyes,
        });
    }
    if matches(&["SimEyes", "CasSimEyes"]) {
        return Some(Eyes);
    }
    if matches!(change, Change::Vampire | Change::Genie)
        && (shader == 0x5388_1019
            || matches(&[
                "SimSkin",
                "SimSkinThumbnail",
                "CasSkin",
                "CASSkinSinglePass",
                "SimRobot",
            ]))
    {
        return Some(Skin);
    }
    None
}

/// What a part looks like in a picture, or nothing for its own material.
/// A `warm` light tints the skin that no occult state replaces.
fn look(change: Option<Change>, warm: bool, shader: u32) -> Option<PortraitSurface> {
    let skin = || {
        ["SimSkin", "SimSkinThumbnail", "SimRobot"]
            .iter()
            .any(|name| name_hash(name) == shader)
    };
    match change {
        Some(Change::Ghost) => surface(Change::Ghost, shader),
        _ => change
            .and_then(|change| surface(change, shader))
            .or_else(|| (warm && skin()).then_some(PortraitSurface::WarmSkin)),
    }
}

pub(super) struct Style<'a> {
    pub state: u32,
    /// Whether the light of the picture warms the skin.
    pub warm: bool,
    pub shaders: &'a [u32],
}

impl<'a> Style<'a> {
    pub(super) fn ghost(kind: u16, shaders: &'a [u32]) -> Self {
        Self {
            state: u32::from(kind) | 1 << 16,
            warm: true,
            shaders,
        }
    }

    pub(super) fn apply(
        &self,
        mesh: &mut GpuMesh,
        profile: &str,
        view: &CameraView,
        vfs: &Vfs,
        gpu: Gpu<'_>,
        preview: &PreviewRenderer,
    ) -> Result<()> {
        let change = change(self.state);
        for (part, &shader) in self.shaders.iter().enumerate() {
            if look(change, self.warm, shader) == Some(PortraitSurface::WarmSkin) {
                let program = PortraitProgram::warm_skin();
                preview.set_portrait_effect(gpu.0, mesh, part, &program, None)?;
            }
        }
        let Some(change) = change else {
            return Ok(());
        };
        let lights = match portrait_lights(vfs, profile)? {
            Some(lights) => lights,
            None => {
                portrait_lights(vfs, "ThumbnailSim")?.context("missing portrait illumination")?
            }
        };
        let ghost = if change == Change::Ghost {
            Some(ghost::material(self.state as u16)?)
        } else {
            None
        };
        let mut pattern = None;
        let [x, y, z] = view.eye();
        for (part, &shader) in self.shaders.iter().enumerate() {
            let Some(kind) = surface(change, shader) else {
                continue;
            };
            let mut program = programs::get(kind, change)?;
            if program.uses_probe() {
                preview.prepare_portrait_probe(gpu.0, gpu.1, || {
                    let (probe, _) =
                        oh_ui::viewer_data::load_default_diffuse_probe(vfs, 64, 256 * 1024)?;
                    Ok(probe)
                })?;
            }
            program.eye = [x, y, z, 1.];
            for i in 0..4 {
                program.set_constant(i, lights.directions[i]);
                program.set_constant(i + 4, lights.colors[i]);
            }
            if let Some(material) = ghost {
                program.noise = material.noise;
                program.set_constant(8, material.colors[0]);
                program.set_constant(9, material.colors[1]);
                // LightingTweaks.w scales the cubemap. The private CAS
                // probe is already authored at the desired exposure.
                if matches!(
                    kind,
                    PortraitSurface::GhostHorse | PortraitSurface::GhostFur
                ) {
                    program.set_constant(10, material.tint);
                    program.set_constant(11, [0., 0., 0., 1.]);
                } else {
                    program.set_constant(10, [0., 0., 0., 1.]);
                }
                if kind == PortraitSurface::GhostHair {
                    program.set_constant(0, material.colors[1]);
                    if pattern.is_none() {
                        let bytes = read(
                            vfs,
                            Tgi {
                                type_id: types::DDS,
                                group: 0,
                                instance: material.image,
                            },
                        )?;
                        pattern = Some(preview.upload_image(
                            gpu.0,
                            gpu.1,
                            &prepare_texture(&bytes, false)?,
                        ));
                    }
                }
            }
            preview.set_portrait_effect(gpu.0, mesh, part, &program, pattern.as_ref())?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn death_identifier_is_independent_of_the_selector_priority() {
        assert_eq!(change(0xffff), None);
        assert_eq!(change(0x1f0005), Some(Change::Ghost));
        assert_eq!(change(0x1e0000), Some(Change::Vampire));
        assert_eq!(change(0x1c0000), Some(Change::Genie));
        assert_eq!(change(0x140000), Some(Change::Werewolf));
        assert_eq!(change(0x040000), Some(Change::Alien));
    }

    #[test]
    fn only_skin_without_a_program_of_its_own_turns_warm() {
        use PortraitSurface::*;
        let look = |change, warm, name| super::look(change, warm, name_hash(name));
        for change in [None, Some(Change::Werewolf), Some(Change::Alien)] {
            for name in ["SimSkin", "SimSkinThumbnail", "SimRobot"] {
                assert_eq!(look(change, true, name), Some(WarmSkin));
                assert_eq!(look(change, false, name), None);
            }
            assert_eq!(look(change, true, "SimHair"), None);
        }
        assert_eq!(look(None, true, "SimEyes"), None);
        assert_eq!(look(Some(Change::Vampire), true, "SimSkin"), Some(Skin));
        assert_eq!(look(Some(Change::Genie), true, "SimSkin"), Some(Skin));
        assert_eq!(look(Some(Change::Ghost), true, "SimSkin"), Some(Ghost));
    }

    #[test]
    fn only_the_glasses_of_a_ghost_change() {
        let glass = |change| look(Some(change), true, name_hash("SimGlass"));
        for change in [
            Change::Vampire,
            Change::Genie,
            Change::Werewolf,
            Change::Alien,
        ] {
            assert_eq!(glass(change), None, "{change:?}");
        }
        assert_eq!(glass(Change::Ghost), Some(PortraitSurface::GhostEyes));
    }

    #[test]
    fn parts_with_a_common_image_keep_their_own_shader_family() {
        let eyes = name_hash("simEyes");
        let skin = name_hash("simSkin");
        let hair = name_hash("simHair");
        assert_eq!(surface(Change::Vampire, skin), Some(PortraitSurface::Skin));
        assert_eq!(surface(Change::Werewolf, skin), None);
        assert_eq!(surface(Change::Werewolf, eyes), Some(PortraitSurface::Eyes));
        assert_eq!(surface(Change::Alien, hair), None);
        assert_eq!(
            surface(Change::Ghost, hair),
            Some(PortraitSurface::GhostHair)
        );
        // A pet's face keeps its own material.
        assert_eq!(surface(Change::Ghost, name_hash("simPetFace")), None);
    }
}
