//! What a catalogue picture of the character editor shows. The part names the
//! camera, the body type chooses the triangles that a fitted camera frames.

/// The first selector. The managed cameras are small positive numbers.
const FIRST: i32 = i32::MIN;
/// Set for a preset of the face, whose detail is its region.
const REGION: u32 = 1 << 22;
const DETAILS: u32 = 0x3fff;
const FACE: u32 = 3;
const SHOES: u32 = 7;
/// Layers of the coat of an animal.
const COAT: u32 = 53;

/// One picture of the catalogue.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CasView {
    /// The body type that is framed, zero for the whole outfit.
    pub body: u32,
    /// The end of the name of its camera.
    pub part: &'static str,
}

/// The selector of the camera for a part of the catalogue, distinct from the
/// managed head and bust indices. Body type zero frames the entire outfit.
/// `clothing` holds the clothing flags of the part, `product` its game pack.
pub fn cas_camera(body: u32, clothing: u32, product: u32) -> Option<i32> {
    let detail = match body {
        // Gloves of a robot count as shoes.
        SHOES => u32::from(product == 21 && clothing & 1 << 19 != 0),
        COAT => clothing >> 25 & 0xf,
        _ => 0,
    };
    Some(FIRST + i32::try_from(u32::from(u8::try_from(body).ok()?) | detail << 8).ok()?)
}

/// The selector for a preset of the face or of the body of an animal.
pub fn blend_camera(region: u32) -> i32 {
    FIRST + (REGION | (region & DETAILS) << 8 | FACE) as i32
}

/// What a selector shows, or nothing for a camera of the scripts.
pub fn cas_view(selector: i32) -> Option<CasView> {
    let bits = u32::try_from(selector.checked_sub(FIRST)?).ok()?;
    let (body, detail) = (bits & 0xff, bits >> 8 & DETAILS);
    let part = match bits >> 22 {
        0 => part(body, detail),
        1 => region(detail),
        _ => return None,
    };
    Some(CasView { body, part })
}

fn region(flags: u32) -> &'static str {
    let any = |mask| flags & mask != 0;
    if any(0x80) {
        return if any(0x400) { "All" } else { "Head" };
    }
    [
        (0x821, "Eyes"),
        (0x2, "Nose"),
        (0xc, "Mouth"),
        (0x10, "Ears"),
        (0x40, "Face"),
        (0x100, "Brow"),
        (0x200, "Jaw"),
        (0x400, "Body"),
        (0x2000, "Tail"),
    ]
    .iter()
    .find_map(|&(mask, name)| any(mask).then_some(name))
    .unwrap_or_default()
}

fn part(body: u32, detail: u32) -> &'static str {
    match body {
        0 => "All",
        1 => "Hair",
        2 => "Scalp",
        3 => "Face",
        5 | 39 | 40 => "Top",
        6 | 36 | 37 => "Bottom",
        SHOES if detail != 0 => "BotArms",
        SHOES => "Shoes",
        8 => "Accessory",
        9 => "AccessoryNecklace",
        10 => "AccessoryNoseRing",
        11 | 31 => "AccessoryEarring",
        12 => "AccessoryGlasses",
        13 => "AccessoryBracelet",
        14 => "AccessoryRing",
        15 => "AccessoryWeddingRing",
        16 => "AccessoryBeard",
        17 | 35 => "Lipstick",
        18 => "EyeShadow",
        19 => "EyeLiner",
        20 => "Blush",
        21 => "CostumeMakeup",
        22 => "Eyebrows",
        23 => "EyeColor",
        24 => "Gloves",
        25 => "Socks",
        26 => "Mascara",
        27..=29 => "MolesFreckles",
        30 => "AccessoryLeftEarring",
        32 => "AccessoryArmband",
        // The game draws a tattoo as a flat pattern, without any view of a body.
        33 | 34 => "",
        38 => "Birthmark",
        41..=43 => "Back",
        44 => "Forearms",
        45 => "Calves",
        46 => "Feet",
        48 => "Tail",
        49 => "Ears",
        50 => "Mane",
        51 => "Collar",
        52 => "Saddle",
        COAT => match detail {
            1 => "Head",
            2 => "Chest",
            3 => "Belly",
            4 => "Back",
            5 => "Tail",
            6 => "LegFL",
            7 => "LegFR",
            8 => "LegRL",
            9 => "LegRR",
            _ => "Body",
        },
        56 => "Horn",
        4 | 47 | 54 | 55 | 57 | 58 => "Body",
        // Past the end of the table the name has no part at all.
        _ => "",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parts_name_their_cameras() {
        let name = |body, clothing, product| {
            let selector = cas_camera(body, clothing, product).expect("a body type");
            cas_view(selector).map(|view| (view.body, view.part))
        };
        assert_eq!(name(0, 0, 1), Some((0, "All")));
        assert_eq!(name(5, 0, 1), Some((5, "Top")));
        assert_eq!(name(7, 1 << 19, 1), Some((7, "Shoes")));
        assert_eq!(name(7, 0, 21), Some((7, "Shoes")));
        assert_eq!(name(7, 1 << 19, 21), Some((7, "BotArms")));
        assert_eq!(name(53, 0x0a00_0000, 10), Some((53, "Tail")));
        assert_eq!(name(53, 0x0a00_0001, 10), Some((53, "Tail")));
        assert_eq!(name(53, 0, 10), Some((53, "Body")));
        assert_eq!(cas_camera(256, 0, 1), None);
    }

    #[test]
    fn presets_of_the_face_name_the_camera_of_their_region() {
        let name = |region| cas_view(blend_camera(region)).map(|view| (view.body, view.part));
        for (region, part) in [
            (0x1, "Eyes"),
            (0x800, "Eyes"),
            (0x2, "Nose"),
            (0x8, "Mouth"),
            (0x200, "Jaw"),
            (0x80, "Head"),
            (0x480, "All"),
            (0x2000, "Tail"),
            (0, ""),
        ] {
            assert_eq!(name(region), Some((3, part)), "region {region:#x}");
        }
    }

    #[test]
    fn cameras_of_the_scripts_show_no_part() {
        for camera in [0, 1, 2, 3, -1] {
            assert_eq!(cas_view(camera), None);
        }
    }
}
