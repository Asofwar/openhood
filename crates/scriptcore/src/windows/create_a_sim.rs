//! The accessors that the scripts of Create a Sim use on the windows of their installed layouts.

use std::collections::BTreeMap;

use super::*;
use anyhow::{Context, Result};

const LAYOUTS: &str =
    "CABArmsSheet CABBasicsSheet CABBodySheet CABBotSheet CABClothingRow CABCompositor \
    CABHeadSheet CABLegsSheet CABLoadRobot CABPartCategory CABPuck CAF CAFCornerConnector \
    CAFStraightConnector CAFThumbItem CAPAccessories CAPBasePeltLayerItem CAPBasics CAPBreeds \
    CAPCCMAdvanced CAPCCMBasic CAPCCMCursors CAPCharacter CAPCoat CAPColoringTMH CAPEyes \
    CAPFBDAdvanced CAPFBDBasic CAPFaceBody CAPFurBlendItem CAPFurShapes CAPPeltLayerItem \
    CAPPetSheet CAPSnout CAPTackCollarSheet CAPUnicorn CASBasics CASBeard CASBodyHair \
    CASBodySlider CASCharacter CASCharacterSheet CASClickOnSim CASClothing CASClothingCategory \
    CASClothingRow CASCompositor CASDresserClothing CASDresserSheet CASEyebrows CASEyes \
    CASFacialDetails CASFamilyScreen CASGenetics CASHair CASHeadEars CASJaw CASLoadSim \
    CASLoadSimGridItem CASMakeup CASMakeupColorGridItem CASMermaid CASMermaidSheet CASMirror \
    CASMirrorSheet CASMoles CASMouth CASNose CASPetCreationDEBUG CASPhysical \
    CASPlasticSurgeryBody CASPlasticSurgeryBodySheet CASPlasticSurgeryFaceSheet CASPuck \
    CASSaveUniform CASScales CASSelectionGrid CASSkinTonePreset CASStylistSheet CASTattoo \
    CASTattooColorGridItem CASTattooDragCursor CASTattooSheet ColorsGridItem \
    CompositorDragCursor CompositorDragCursorCAB EyeColorMultiPresetGridItem \
    EyeColorPresetGridItem FavoritesGridItem GenericCasItem GenericCasItemGrow_115x115 \
    GenericSupernaturalItem HairColorPresetGridItem HairColorShiftPresetGridItem \
    MaterialsGridItem MolesFrecklesEntry TinyHairColorPresetGridItem \
    TinyHairColorShiftGridItem";

const BUTTON_SELECTED: u32 = 0xeec1_d001;
const TEXT_COLOR: u32 = 0x6f43_fccd;
const IMAGE: u32 = 0x4f3c_4a26;
const DURATION: u32 = 0x4f2b_0000;

/// Every refusal of an access that a normal opening makes, by class and field.
#[derive(Default)]
struct Refused(BTreeMap<(u32, u32, &'static str), (usize, String)>);

impl Refused {
    fn check(&mut self, ok: bool, class: u32, property: u32, access: &'static str, layout: &str) {
        if !ok {
            let row = self.0.entry((class, property, access)).or_default();
            row.0 += 1;
            row.1 = layout.to_owned();
        }
    }
}

fn words(family: Family) -> &'static [u32] {
    match family {
        Family::Button => &[BUTTON_SELECTED],
        Family::Slider => &[0xeec1_e001, 0xeec1_e002, 0xeec1_e003],
        Family::Scrollbar => &[
            0xeec1_c001,
            0xeec1_c002,
            0xeec1_c003,
            0xeec1_c004,
            0xeec1_c006,
        ],
        Family::Text => &[TEXT_COLOR],
        Family::TextEdit => &[0x0ff1_1735, 0x0ff1_1736, 0x0ff1_1737],
        Family::Grid => &[0xeec2_b00e, 0xeec2_b00f],
        _ => &[],
    }
}

fn check_window(windows: &Mutex<WindowRegistry>, handle: u32, name: &str, refused: &mut Refused) {
    let events = |_: UiEvent| {};
    let (class, family) = {
        let r = lock(windows);
        (r.windows[&handle].class, family(&r.windows[&handle]))
    };
    let all = [FLAGS_PROPERTY, ID_PROPERTY, 0xeec1_b004, 0xeec1_b009];
    for &property in all.iter().chain(words(family)) {
        let value = {
            let r = lock(windows);
            uint32_field(&r, handle, property)
                .or_else(|| uint32::absent(&r, handle, property).then_some(0))
        };
        refused.check(value.is_some(), class, property, "get word", name);
        // The scripts only read the counts of a grid and the range of a scroll bar.
        if matches!(
            property,
            0xeec2_b00e | 0xeec2_b00f | 0xeec1_c002..=0xeec1_c004
        ) {
            continue;
        }
        let ok = set_uint32_with(windows, &events, handle, property, value.unwrap_or(0))
            || uint32::absent(&lock(windows), handle, property);
        refused.check(ok, class, property, "set word", name);
    }
    for property in [CAPTION_PROPERTY, TOOLTIP_PROPERTY] {
        // `Caption` of a slider or a grid is not used.
        let used = property == TOOLTIP_PROPERTY
            || matches!(
                family,
                Family::Window | Family::Button | Family::Text | Family::TextEdit | Family::Combo
            );
        if !used {
            continue;
        }
        let read = lock(windows).windows[&handle]
            .string_field(property)
            .is_some();
        refused.check(read, class, property, "get text", name);
        if family != Family::TextEdit || property != CAPTION_PROPERTY {
            let ok = set_string_with(windows, &events, handle, property, "Ann".into());
            refused.check(ok, class, property, "set text", name);
        }
    }
    let area = float_fields::rectangle(&lock(windows), handle, AREA_PROPERTY);
    refused.check(area.is_some(), class, AREA_PROPERTY, "get area", name);
    if let Some(Some([left, top, right, bottom])) = area {
        let moved = [left + 3., top, right + 5., bottom + 2.];
        let ok = set_rect_float_with(windows, &events, handle, AREA_PROPERTY, moved);
        refused.check(ok, class, AREA_PROPERTY, "set area", name);
    }
    // The scripts draw their own classes by other means than `Drawable`.
    if lock(windows).windows[&handle].factory {
        return;
    }
    let drawable = drawable_property_with(&mut lock(windows), handle, DRAWABLE_PROPERTY, 0);
    refused.check(
        drawable.is_some(),
        class,
        DRAWABLE_PROPERTY,
        "get drawable",
        name,
    );
    let Some(drawable) = drawable.filter(|&d| d != 0) else {
        return;
    };
    let class = lock(windows)
        .drawable_object(drawable)
        .map_or(0, |d| d.class);
    if class == images::MULTI_DRAWABLE {
        for index in 0..4 {
            let child =
                drawable_property_with(&mut lock(windows), drawable, images::DRAWABLES, index);
            refused.check(
                child.is_some(),
                class,
                images::DRAWABLES,
                "get drawable",
                name,
            );
        }
        return;
    }
    let field = if family == Family::Button {
        0x0f3a_c75e
    } else {
        IMAGE
    };
    let found = images::image_property_with(windows, &|_| Some(true), drawable, field, 0);
    refused.check(found.is_some(), class, field, "get image", name);
    let ok = images::set_image_property_with(&mut lock(windows), drawable, field, 0, 0);
    refused.check(ok.is_some(), class, field, "set image", name);
}

#[test]
#[ignore = "requires the installed UI package"]
fn installed_create_a_sim_layouts_take_the_accesses_of_the_scripts() -> Result<()> {
    let game = std::env::var_os("OPENHOOD_GAME_DIR").context("set OPENHOOD_GAME_DIR")?;
    let ui = std::path::Path::new(&game).join("Game/Bin/UI/UI.package");
    let package = oh_dbpf::Package::open(ui)?;
    let mut refused = Refused::default();
    let (mut layouts, mut count, mut found) = (0, 0, 0);
    for name in LAYOUTS.split_whitespace() {
        let instance = crate::clip_ids::name_hash(name.as_bytes());
        let entry = package
            .entries()
            .iter()
            .find(|e| e.tgi.type_id == LAYOUT_TYPE && e.tgi.instance == instance)
            .context(name)?;
        let graph = parse_layout(&package.read(entry)?)?;
        let build = |factories: BTreeSet<u32>| {
            let mut registry = WindowRegistry::new();
            registry.factories = factories;
            registry.windows.get_mut(&MAIN_WINDOW).unwrap().actual = Some([0., 0., 1366., 768.]);
            let windows = Mutex::new(registry);
            build_layout(&windows, &|_| {}, &graph, Some(MAIN_WINDOW)).context(name)?;
            anyhow::Ok(windows)
        };
        // The scripts register a factory for every class of their own.
        let own = {
            let windows = build(BTreeSet::new())?;
            let r = lock(&windows);
            r.windows
                .values()
                .filter(|w| family(w) == Family::Other)
                .map(|w| w.class)
                .collect()
        };
        let windows = build(own)?;
        layouts += 1;
        let handles: Vec<u32> = lock(&windows).windows.keys().copied().collect();
        for handle in handles.into_iter().filter(|&h| h != MAIN_WINDOW) {
            count += 1;
            check_window(&windows, handle, name, &mut refused);
            for index in 0..8 {
                let effect = effects::effect_list_with(&mut lock(&windows), handle, 3, index, 0);
                let class = lock(&windows).windows[&handle].class;
                refused.check(effect.is_some(), class, 0, "get effect", name);
                let Some(effect) = effect.filter(|&e| e != 0).map(|e| e as u32) else {
                    break;
                };
                found += 1;
                let value = float_property_with(&lock(&windows), effect, DURATION);
                refused.check(value.is_some(), class, DURATION, "get duration", name);
            }
        }
    }
    println!("{layouts} layouts, {count} windows, {found} effects");
    for ((class, property, access), (times, layout)) in &refused.0 {
        println!("REFUSED {access} class={class:#010X} property={property:#010X} times={times} last={layout}");
    }
    assert!(refused.0.is_empty());
    Ok(())
}
