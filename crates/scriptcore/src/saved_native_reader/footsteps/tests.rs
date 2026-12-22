use super::*;

fn clothing(kind: u32, clothing_flags: u32, shoes: &str) -> Clothing<'_> {
    Clothing {
        kind,
        clothing_flags,
        shoes,
    }
}

fn steps(species: u32, parts: impl IntoIterator<Item = Clothing<'static>>) -> String {
    Wearer::new(species, parts).footwear(false).to_owned()
}

#[test]
fn shoes_come_before_the_body_and_only_a_marked_bottom_covers_the_feet() {
    let heel = || clothing(SHOES, 0, "heel");
    let suit = || clothing(BODY, 0, "robot");
    assert_eq!(steps(0x100, []), "bare");
    assert_eq!(steps(0x100, [clothing(SHOES, 0, "")]), "bare");
    assert_eq!(steps(0x100, [suit(), heel()]), "heel");
    assert_eq!(steps(0x100, [heel(), suit()]), "heel");
    assert_eq!(steps(0x100, [suit(), clothing(SHOES, 0, "")]), "robot");
    assert_eq!(steps(0x100, [clothing(BOTTOM, 0, "bot")]), "bare");
    assert_eq!(steps(0x100, [clothing(BOTTOM, WITH_SHOES, "bot")]), "bot");
    assert_eq!(steps(0x100, [clothing(SHOES, WITH_SHOES, "slip")]), "bare");
    let boots = clothing(BOTTOM, WITH_SHOES, "bot");
    assert_eq!(steps(0x100, [boots, heel()]), "bot");
}

#[test]
fn animals_step_as_their_species_and_snow_hides_the_footwear() {
    let shod = |species: u32| Wearer::new(species | 0x20, [clothing(SHOES, 0, "heel")]);
    for (species, word, snow) in [
        (0, "heel", "sim"),
        (0x100, "heel", "sim"),
        (0x200, "horse", "sim"),
        (0x300, "cat", "paw"),
        (0x400, "ldog", "paw"),
        (0x500, "sdog", "paw"),
        (0x600, "deer", "paw"),
        (0x700, "raccoon", "paw"),
    ] {
        assert_eq!(shod(species).footwear(false), word);
        assert_eq!(shod(species).footwear(true), snow);
    }
}

#[test]
fn only_a_saddled_horse_creaks_and_only_a_pet_with_a_collar_rings() {
    let tack = [0, SADDLE, COLLAR].map(|kind| clothing(kind, 0, ""));
    for (species, saddle, rings) in [
        (0x100, "bareback", false),
        (0x200, "saddle", false),
        (0x300, "bareback", true),
        (0x400, "bareback", true),
        (0x500, "bareback", true),
        (0x700, "bareback", false),
    ] {
        let bare = Wearer::new(species, []);
        assert_eq!((bare.tack(), bare.has_tags()), ("bareback", false));
        let parts = tack.iter().map(|part| clothing(part.kind, 0, ""));
        let worn = Wearer::new(species, parts);
        assert_eq!(
            (worn.tack(), worn.has_tags()),
            (saddle, rings),
            "{species:x}"
        );
    }
}

#[test]
fn a_rug_without_a_word_leaves_the_step_to_the_next_rug_and_then_to_the_floor() {
    let step = |rugs: &[u64], rain| {
        let covering = |rug| (rug == 5).then(|| "cloth".to_owned());
        word(rugs, covering, || Ok(rain), Ok("wood".into())).unwrap()
    };
    assert_eq!(step(&[4, 5], true), "cloth");
    assert_eq!(step(&[4], true), "puddle");
    assert_eq!(step(&[4], false), "wood");
    assert_eq!(step(&[], false), "wood");
}

#[test]
fn every_ground_material_has_a_word() {
    let expected = [
        ("generic", vec![0, 11, 16, 30, 40, u32::MAX]),
        ("cment", vec![1, 5, 31, 32]),
        ("cpet", vec![6]),
        ("gravel", vec![7, 10, 14, 15, 18, 19]),
        ("grass", vec![12, 13, 33]),
        ("lino", vec![17]),
        ("marble", vec![20, 21, 27, 28, 34]),
        ("sand", vec![22, 23]),
        ("wood", vec![24, 25]),
        ("wdeck", vec![26]),
        ("metal", vec![29]),
        ("puddle", vec![35, 37, 38, 39]),
    ];
    for (word, indices) in expected {
        for index in indices {
            assert_eq!(ground_word(index), word, "{index}");
        }
    }
}

/// Every floor of the save under every footwear in it, against the sounds
/// of the installed game, and what one step costs.
#[test]
#[ignore = "requires OPENHOOD_BOOT_SAVE and OPENHOOD_GAME_DIR"]
fn installed_steps_of_a_saved_world() -> Result<()> {
    use crate::route_search::world_lot::{LotPoint, LotView};
    use crate::saved_native_reader::{
        component_queries::SavedComponents, SavedNativeReader, TEST_WORLD,
    };
    use oh_formats::types;
    use oh_world::native_objects::{NativeObjectState, NativeObjects, NativeTransform};
    use std::collections::{BTreeMap, BTreeSet};
    use std::time::{Duration, Instant};

    let _guard = TEST_WORLD.lock().unwrap_or_else(PoisonError::into_inner);
    let path = std::env::var_os("OPENHOOD_BOOT_SAVE").context("missing save slot")?;
    let slot = crate::save_slot::IndexedSaveSlot::open(std::path::Path::new(&path))?;
    let graph = slot.active_world_objects()?;
    let graph = oh_formats::save_objects::parse(&graph)?;
    let saved = crate::saved_world_objects::parse(slot.active_world(), &graph)?;
    let routing = crate::saved_world_routing::SavedWorldRouting::open(&slot)?;
    let package = slot.active_world_package();
    let _mount = crate::save_resource_scope::mount_saved_world(package.clone(), None, None)?;
    let objects = saved.objects.iter().filter_map(|object| {
        let at = object.transform.as_ref()?;
        Some(NativeObjectState {
            guid: object.guid,
            group: object.group_id,
            group_origin: [0.; 3],
            group_heading: 0.,
            destination_frame: Some(Default::default()),
            spatial: object.spatial,
            lighting_dimmer: None,
            sacs: false,
            audio: object.audio,
            catalog: object.catalog,
            preset: object.preset,
            visual: None,
            slot_resource: None,
            managed_record: None,
            location: object.location,
            transform: Some(NativeTransform {
                position: at.position,
                rotation: at.rotation,
                parent: None,
            }),
        })
    });
    let reader = SavedNativeReader::mount(
        NativeObjects::from_saved(objects)?,
        [],
        vec![],
        1,
        vec![],
        Default::default(),
        Some(routing),
    )?;
    {
        let mut readers = READERS.lock().unwrap();
        let reader = readers.active.as_mut().unwrap();
        for object in &saved.objects {
            let state = SavedComponents::from_saved(object);
            reader.components.insert(object.guid, state);
        }
    }
    let footprints = saved.objects.iter();
    let footprints = footprints.filter_map(|o| Some((o.guid, o.footprint.clone()?)));
    reader.set_footprints(footprints.collect())?;

    let clock = Instant::now();
    prepare();
    eprintln!("R125 prepared in {:?}", clock.elapsed());
    let looked_at = READERS.lock().unwrap().active.as_ref().unwrap().rugs.next;
    assert_ne!(looked_at, 0);

    let mut worn = BTreeMap::<String, usize>::new();
    let mut outfits = [Duration::ZERO; 2];
    let sims: Vec<_> = saved
        .objects
        .iter()
        .filter(|object| object.sim_component)
        .map(|object| object.guid)
        .collect();
    for time in &mut outfits {
        worn.clear();
        let clock = Instant::now();
        for &sim in &sims {
            let word = match wearer(sim) {
                Ok(wearer) => wearer.footwear(false).to_owned(),
                Err(error) => format!("error {error:#}"),
            };
            *worn.entry(word).or_default() += 1;
        }
        *time = clock.elapsed();
    }
    eprintln!("R125 sims={} outfits={outfits:?} worn={worn:?}", sims.len());

    let mut floors = BTreeMap::<String, usize>::new();
    let [mut rugs, mut asked] = [0_u32; 2];
    let mut spent = Duration::ZERO;
    let mut whole = Duration::ZERO;
    let started = Instant::now();
    let mut slowest = Duration::ZERO;
    for entry in package
        .entries()
        .iter()
        .filter(|entry| entry.tgi.type_id == types::LDES && entry.tgi.group == 0)
    {
        let lot = LotView::read(&package, entry.tgi.instance).context("unreadable lot")?;
        let [width, depth, _] = lot.grid_dimensions().ok().context("missing dimensions")?;
        for [x, z] in (0..width).flat_map(|x| (0..depth).map(move |z| [x, z])) {
            let [x, z] = [x, z].map(|v| v as f32 + 0.4);
            for level in -1..4 {
                let Ok(y) = lot.floor_at(LotPoint { x, y: 0., z }, level, true) else {
                    continue;
                };
                let [world_x, world_z] = lot.world_xz([x, z]);
                let mut rugged = false;
                let clock = Instant::now();
                let found = {
                    let mut readers = READERS.lock().unwrap();
                    let reader = readers.active.as_mut().unwrap();
                    under(reader, &package, [world_x, y, world_z])
                };
                let word = match found {
                    Ok(ground) => {
                        rugged = !ground.rugs.is_empty();
                        rugs += u32::from(rugged);
                        let word = word(
                            &ground.rugs,
                            sound_objects::covering,
                            || Ok(false),
                            ground.bare,
                        );
                        word.unwrap_or_else(|error| format!("error {error:#}"))
                    }
                    Err(error) => format!("error {error:#}"),
                };
                let time = clock.elapsed();
                spent += time;
                if rugged {
                    whole += time;
                }
                slowest = slowest.max(time);
                asked += 1;
                *floors.entry(word).or_default() += 1;
            }
        }
    }
    eprintln!(
        "R125 tiles={asked} in {:?} rugs={rugs} on rugs={:?} mean={:?} slowest={slowest:?} floors={floors:#?}",
        started.elapsed(),
        whole / rugs.max(1),
        spent / asked
    );

    let vfs = crate::resources::player_vfs()?;
    let mut names = BTreeSet::new();
    for entry in vfs.iter_type(types::CLIP) {
        // Some installed entries have no data.
        let Ok(bytes) = vfs.read(&entry) else {
            continue;
        };
        let Ok(table) = oh_formats::clip::parse_events(&bytes) else {
            continue;
        };
        for name in table.events.iter().filter_map(|event| event.sound()) {
            if name.starts_with(b"foot_") {
                names.insert(String::from_utf8_lossy(name).into_owned());
            }
        }
    }
    let mut missing = BTreeMap::<String, usize>::new();
    let mut count = [0; 2];
    let words = worn.keys().map(|word| (false, word.as_str()));
    let snow = [(true, "sim"), (true, "paw")];
    for (on_snow, shoe) in words.chain(snow) {
        let grounds: Vec<_> = if on_snow {
            vec![SNOW]
        } else {
            floors.keys().map(String::as_str).collect()
        };
        for ground in grounds {
            for name in &names {
                let full = format!("{name}_{ground}_{shoe}");
                let found = !matches!(
                    crate::object_audio::resolve(vfs, &full, Some(3))?,
                    crate::object_audio::Source::Unplayable
                );
                count[usize::from(found)] += 1;
                if !found {
                    *missing.entry(format!("{ground}_{shoe}")).or_default() += 1;
                    if name == "foot_step" {
                        eprintln!("R125 no plain step {ground}_{shoe}");
                    }
                }
            }
        }
    }
    eprintln!(
        "R125 names={} exist={} absent={} by pair={missing:#?}",
        names.len(),
        count[1],
        count[0]
    );
    Ok(())
}
