//! The looks of vampires, genies, werewolves and aliens in the scene. A part
//! changes only if the installed game has such a variant of its shader.
use oh_formats::audio_tuning::name_hash;
use oh_render::preview::OccultSurface;
use oh_scriptcore::sim_frame::{ALIEN, GENIE, VAMPIRE, WEREWOLF};

/// The surface that replaces a Sim shader under these looks. The eyes of a
/// genie and the skin of a werewolf and an alien are drawn like those of any
/// Sim: what is special about them is in the outfit and the skin tone.
fn surface(looks: u32, shader: u32) -> Option<OccultSurface> {
    let is = |names: &[&str]| names.iter().any(|name| name_hash(name) == shader);
    let any = |kinds: u32| looks & kinds != 0;
    if any(VAMPIRE | GENIE)
        && is(&[
            "SimSkin",
            "SimSkinThumbnail",
            "CasSkin",
            "CASSkinSinglePass",
        ])
    {
        Some(OccultSurface::Skin)
    } else if any(VAMPIRE | WEREWOLF | ALIEN) && is(&["SimEyes", "CasSimEyes"]) {
        Some(if any(ALIEN) {
            OccultSurface::BlackEyes
        } else {
            OccultSurface::BrightEyes
        })
    } else {
        None
    }
}

/// The parts of a model that these looks change.
pub(super) fn parts(looks: u32, shaders: &[u32]) -> Vec<(usize, OccultSurface)> {
    if looks == 0 {
        return Vec::new();
    }
    let parts = shaders.iter().enumerate();
    parts
        .filter_map(|(part, &shader)| Some((part, surface(looks, shader)?)))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_kind_changes_the_parts_that_have_a_variant_for_it() {
        use OccultSurface::{BlackEyes, BrightEyes, Skin};
        let shaders = [
            "SimSkin", "SimEyes", "SimHair", "SimGlass", "SimRobot", "SimSkin",
        ];
        let shaders = shaders.map(name_hash);
        let look = |looks| parts(looks, &shaders);
        assert_eq!(look(0), []);
        assert_eq!(look(VAMPIRE), [(0, Skin), (1, BrightEyes), (5, Skin)]);
        assert_eq!(look(GENIE), [(0, Skin), (5, Skin)]);
        assert_eq!(look(WEREWOLF), [(1, BrightEyes)]);
        assert_eq!(look(ALIEN), [(1, BlackEyes)]);
        assert_eq!(look(GENIE | ALIEN), [(0, Skin), (1, BlackEyes), (5, Skin)]);
    }
}
