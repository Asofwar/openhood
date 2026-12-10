use oh_dbpf::Package;
use oh_formats::lot::{parse_key_table, parse_placements};

#[test]
#[ignore = "requires the P01 Aurora Skies .nhd in OPENHOOD_TEST_NHD"]
fn saved_city_hall_visual_components() {
    visit_placement(0xae66_0050_4969_08d0, 0x2a9e0050b9d0a980, |row| {
        assert_eq!(row.model_material, Some(0x2ea8fb98));
        assert_eq!(row.visual_state, Some((0, u32::MAX)));
    });
}

#[test]
#[ignore = "requires the P01 Aurora Skies .nhd in OPENHOOD_TEST_NHD"]
fn saved_home_ceiling_light_visibility() {
    visit_placement(0xae66_0050_4969_0af0, 0x880f_00e0_8bdd_6870, |row| {
        assert_eq!(row.visual_visible, Some(true));
    });
}

fn visit_placement(lot: u64, guid: u64, check: impl Fn(oh_formats::lot::Placement<'_>)) {
    let package = Package::open(std::env::var_os("OPENHOOD_TEST_NHD").unwrap()).unwrap();
    let read = |kind, group| {
        package
            .read(
                package
                    .entries()
                    .iter()
                    .find(|entry| {
                        entry.tgi.type_id == kind
                            && entry.tgi.group == group
                            && entry.tgi.instance == lot
                    })
                    .unwrap(),
            )
            .unwrap()
    };
    let data = read(0x4d1a5589, 0);
    let keys = read(0x05ed1226, 0x00f0b54d);
    let keys = parse_key_table(&keys).unwrap();
    let mut found = false;
    parse_placements(&data)
        .unwrap()
        .read_records(&keys, |row| {
            if row.prefix.id == guid {
                found = true;
                check(row);
            }
        })
        .unwrap();
    assert!(found);
}
