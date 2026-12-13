use super::*;

fn key(i: u64) -> Tgi {
    Tgi {
        type_id: types::CASP,
        group: 0,
        instance: i,
    }
}

fn item(key: Tgi, ages: u32, body: u32, categories: u32) -> [u8; 72] {
    let mut record = [0; 72];
    record[..16].copy_from_slice(&managed_key_bytes(Some(key)));
    record[16..20].copy_from_slice(&ages.to_le_bytes());
    record[20..24].copy_from_slice(&body.to_le_bytes());
    record[24..28].copy_from_slice(&categories.to_le_bytes());
    record
}

fn draws() -> Draws {
    Draws {
        source: JobRandom(1),
        candidate: JobRandom(1),
    }
}

fn request(ages: u32, body: u32) -> Request {
    Request {
        naked: None,
        ages,
        body,
        categories: EVERYDAY | VALID_FOR_RANDOM,
    }
}

#[test]
fn replacement_requires_the_whole_naked_key_or_the_parts_own_key() {
    let naked = Tgi {
        group: 0x0080_0123,
        ..key(0x1234_5678_1357_2468)
    };
    let mut linked = item(key(2), 0x3120, 5, u32::MAX);
    linked[48..64].copy_from_slice(&managed_key_bytes(Some(naked)));
    let linked = Part::from_record(linked);
    let mut filter = request(0x1120, 5);
    filter.naked = Some(managed_key_bytes(Some(naked)));
    assert!(filter.matches(&linked, true));
    assert!(filter.matches(&Part::from_record(item(naked, 0x1120, 5, u32::MAX)), true));

    for index in [0, 4, 8, 12] {
        let mut changed = filter;
        changed.naked.as_mut().unwrap()[index] ^= 1;
        assert!(!changed.matches(&linked, true));
    }
    let mut parent_only = item(key(3), 0x1120, 5, u32::MAX);
    parent_only[32..48].copy_from_slice(&managed_key_bytes(Some(naked)));
    assert!(!filter.matches(&Part::from_record(parent_only), true));
}

#[test]
fn keyed_selection_never_relaxes_outerwear_or_shares_dog_sizes() {
    let reference = key(1);
    let bytes = managed_key_bytes(Some(reference));
    let mut outer = request(0x1120, 3);
    outer.categories = OUTERWEAR | VALID_FOR_RANDOM;
    outer.naked = Some(bytes);
    let everyday = Part::from_record(item(reference, 0x1120, 3, EVERYDAY | VALID_FOR_RANDOM));
    assert!(!outer.matches(&everyday, true));
    assert_eq!(outer.categories, OUTERWEAR | VALID_FOR_RANDOM);

    let mut layer = request(0x1420, 53);
    layer.naked = Some(bytes);
    for (flags, body, categories) in [
        (0x1520, 53, u32::MAX),
        (0x2420, 53, u32::MAX),
        (0x1410, 53, u32::MAX),
        (0x1420, 54, u32::MAX),
        (0x1420, 53, EVERYDAY),
    ] {
        assert!(!layer.matches(
            &Part::from_record(item(reference, flags, body, categories)),
            true
        ));
    }
    assert!(layer.matches(
        &Part::from_record(item(reference, 0x1420, 53, u32::MAX)),
        true
    ));
}

#[test]
fn replacement_with_an_empty_type_uses_the_normal_random_pool() {
    let zero_type = Tgi {
        type_id: 0,
        ..key(7)
    };
    let mut filter = Request::replacement(managed_key_bytes(Some(zero_type)), 0x1420, EVERYDAY, 53);
    assert!(filter.matches(&Part::from_record(item(key(42), 0x1520, 53, 0)), true));
}

#[test]
fn the_group_names_the_product_and_preserves_the_requested_low_bits() {
    assert!(product_enabled(0x0100_0000, 1));
    assert!(!product_enabled(0x4800_0000, 1));
    assert!(product_enabled(0x4800_0000, 1 << 9));
    assert!(product_enabled(0xa000_0000, 1 << 20));
    assert!(product_enabled(0xa800_0000, 1));
    let full = Tgi {
        group: 0x4800_0000,
        ..key(55)
    };
    let alias = Tgi {
        group: full.group | 0x10203,
        ..full
    };
    let row = |id| item(id, 0x1420, 47, 0x20_0002);
    let catalog = Catalog::build([(full, false, row(full))].into_iter());
    assert_eq!(catalog.lookup(alias), Some(row(alias)));
    assert_eq!(catalog.lookup(key(55)), None);
}

#[test]
fn body_age_sex_species_and_all_categories_are_required_for_regular_parts() {
    let valid = Part::from_record(item(key(2), 0x3460, 47, 0x20_0006));
    let all = Part::from_record(item(key(3), 0x3020, 47, u32::MAX));
    assert!(request(0x1420, 47).matches(&valid, true));
    assert!(request(0x2420, 47).matches(&valid, false));
    assert!(!request(0x1420, 49).matches(&valid, true));
    assert!(!request(0x1410, 47).matches(&valid, false));
    assert!(!request(0x1520, 47).matches(&valid, true));
    assert!(request(0x1120, 47).matches(&all, true));
    let no_random = Part::from_record(item(key(4), 0x1420, 47, EVERYDAY));
    assert!(!request(0x1420, 47).matches(&no_random, false));
}

#[test]
fn both_sizes_of_dog_share_pelt_layers_but_subtypes_stay_distinct() {
    for layer in [53, 54] {
        let part = Part::from_record(item(key(4), LITTLE_DOG | 0x2004, layer, 0x0400_0000));
        let mut filter = request(DOG | 0x1020, layer);
        assert!(!filter.matches(&part, true));
        filter.categories |= 0x0400_0000;
        assert!(filter.matches(&part, false));
        filter.categories |= PELT_FLAGS;
        assert!(filter.matches(&part, true));
        filter.ages = HUMAN;
        assert!(!filter.matches(&part, true));
        let any = Part::from_record(item(key(5), SPECIES, layer, 0));
        assert!(filter.matches(&any, true));
    }
}

#[test]
fn only_random_accessories_can_revert_to_everyday_for_the_remaining_walk() {
    for body in [3, 4, 5, 6, 7, 8] {
        let mut filter = Request {
            naked: None,
            ages: 0x1020,
            body,
            categories: VALID_FOR_RANDOM | OUTERWEAR,
        };
        let part = Part::from_record(item(key(7), 0x1120, body, EVERYDAY | VALID_FOR_RANDOM));
        assert!(!filter.matches(&part, false));
        assert_eq!(filter.matches(&part, true), !(4..=7).contains(&body));
        if !(4..=7).contains(&body) {
            assert_eq!(filter.categories, EVERYDAY | VALID_FOR_RANDOM);
        }
    }
}

#[test]
fn exact_hash_collisions_are_distinct_and_the_second_table_is_a_fallback() {
    let mut random = draws();
    let req = request(0x1420, 49);
    let a = item(key(1), req.ages, 49, req.categories);
    let b = item(key(1 + (1 << 32)), req.ages, 49, req.categories);
    let c = item(key(3), req.ages, 47, req.categories);
    let catalog = Catalog::build(
        [
            (key(1), false, a),
            (key(1 + (1 << 32)), false, b),
            (key(3), true, c),
        ]
        .into_iter(),
    );
    assert_eq!(catalog.choose(req, false, &mut random), Some(b));
    assert_eq!(random.candidate, JobRandom(1));
    assert_eq!(catalog.choose(req, true, &mut random), Some(b));
    assert_eq!(
        catalog.choose(request(0x1420, 47), true, &mut random),
        Some(c)
    );
    assert_eq!(catalog.choose(request(0x1420, 48), true, &mut random), None);
}

#[test]
#[ignore = "requires an installed copy with the Pets expansion"]
fn installed_catalog_resolves_the_live_pet_parts() -> anyhow::Result<()> {
    let vfs = player_vfs()?;
    let products = super::super::configured_path("OPENHOOD_GAME_DIR")?;
    let products =
        super::super::product_flags(|name| products.join(name).join("GameData").is_dir());
    let catalog = Catalog::read(vfs, products);
    let mut random = draws();
    for body in [47, 48, 49, 54, 23] {
        let mut filter = request(0x1420, body);
        let record = catalog.choose(filter, true, &mut random).expect("pet part");
        let key = super::super::managed_key(record[..16].try_into().unwrap());
        assert!(filter.matches(&Part::from_record(record), true));
        assert_eq!(catalog.lookup(key), Some(record));
    }
    eprintln!(
        "CASP: {} regular and {} downloaded",
        catalog.regular.len(),
        catalog.downloaded.len()
    );
    Ok(())
}
