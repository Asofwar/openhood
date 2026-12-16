use super::*;
use serde_json::{json, Value};

fn item(id: u64, kind: u32, score: i32) -> Value {
    json!({"id":id, "kind":kind, "price":7, "ofb_id":format!("example-{id}"), "score":score})
}

fn snapshot(items: Vec<Value>) -> Value {
    json!({"balance":68,"views_per_cycle":2,"cas_set_limit":1,"tns_skip":2,
        "tns_single_limit":1,"tns_first":1,"items":items})
}

fn catalog(items: Vec<Value>) -> Catalog {
    serde_json::from_value(snapshot(items)).unwrap()
}

#[test]
fn metadata_keeps_all_64_bits_and_separate_output_columns() {
    use Property::*;
    let mut world = item(1, 5, -1);
    world["presets"] = json!(["12345678:9ABCDEF0:123456789ABCDEF0"]);
    world["world"] = json!({"lots":21,"residential":15,"sims":81,"occupied":7,"commercial":6});
    world["icon"] = json!([17, 3]);
    world["effects"] = json!([[4, 18], [9, 0]]);
    world["members"] = json!([0, 99, 0x1_0000_0002u64]);
    let data = catalog(vec![world, item(0x1_0000_0002, 1, 0)]);
    for op in 0..=21 {
        assert!(data.property(1, op, 0).is_some());
    }
    assert_eq!(data.property(1, 3, 0), Some(Word(u32::MAX)));
    assert_eq!(
        data.property(1, 5, 0),
        Some(Key(Tgi {
            type_id: 0x1234_5678,
            group: 0x9abc_def0,
            instance: 0x1234_5678_9abc_def0
        }))
    );
    assert_eq!(
        data.property(1, 5, 5),
        Some(Key(Tgi {
            type_id: 0,
            group: 0,
            instance: 0
        }))
    );
    assert_eq!(data.property(1, 7, 0), Some(Pair([17, 3])));
    assert_eq!(data.property(1, 8, 1), Some(Pair([9, 0])));
    assert_eq!(data.property(1, 8, 2), None);
    assert_eq!(data.property(1, 14, 1), Some(Member(0)));
    assert_eq!(data.property(1, 14, 2), Some(Member(0x1_0000_0002)));
    assert_eq!(
        data.property(1, 17, 0),
        Some(World(
            21,
            Tgi {
                type_id: 15,
                group: 81,
                instance: (7u64 << 32) | 6,
            }
        ))
    );
    assert_eq!(data.property(1, 22, 0), None);
    assert_eq!(data.property(2, 0, 0), None);
}

#[test]
fn thumbnail_requires_the_exact_preset_on_the_named_product() {
    let key = Tgi {
        type_id: 0x0cc0_ec90,
        group: 0x0123_4567,
        instance: 0x1_0000_0008,
    };
    let mut product = item(key.instance, 1, 1);
    product["presets"] = json!([key.to_string()]);
    let data = catalog(vec![product]);
    assert!(data.has_preset(key));
    assert!(!data.has_preset(Tgi { group: 9, ..key }));
    assert!(!data.has_preset(Tgi { instance: 8, ..key }));
}

#[test]
fn duplicate_keys_and_malformed_presets_reject_the_entire_update() {
    assert!(
        serde_json::from_value::<Catalog>(snapshot(vec![item(8, 1, 0), item(8, 2, 0)])).is_err()
    );
    let mut row = item(10, 1, 0);
    row["presets"] = json!(["not a key"]);
    assert!(serde_json::from_value::<Catalog>(snapshot(vec![row])).is_err());
}

#[test]
fn a_refresh_preserves_counters_but_only_the_service_can_change_the_balance() {
    let mut data = catalog(vec![item(1, 1, 1), item(2, 1, 5)]);
    assert_eq!(data.balance(true), 68);
    assert_eq!(data.balance(false), 0);
    assert!(data.single_first());
    assert!(!data.should_show());
    assert!(!data.should_show());
    assert_eq!(data.service_item(2), Some(("example-2", 7)));
    assert_eq!(data.service_item(3), None);
    data.viewed(3);
    data.viewed(2);
    assert_eq!(data.list(List::Product(0)), [2, 1]);
    let mut next = catalog(vec![item(1, 1, 1), item(2, 1, 5)]);
    next.inherit(&mut data);
    assert!(next.should_show());
    assert!(!next.should_show());
    next.viewed(2);
    assert_eq!(next.list(List::Product(0)), [1, 2]);
    assert_eq!(next.balance(true), 68);
}

#[test]
fn coverage_propagates_through_sets_without_following_cycles_forever() {
    let mut rows = (1..=6).map(|id| item(id, 3, 1)).collect::<Vec<_>>();
    rows[0]["members"] = json!([2, 3]);
    rows[0]["owned"] = json!(true);
    rows[1]["members"] = json!([1, 4]);
    rows[4]["members"] = json!([3, 4]);
    rows[5]["members"] = json!([4, 77]);
    let data = catalog(rows);
    assert_eq!(data.list(List::Product(0)), [6]);
    assert_eq!(data.property(1, 14, 0), Some(Property::Member(2)));
}

#[test]
fn build_and_buy_require_both_active_subcategories_and_honor_exclusions() {
    let mut rows = (1..=5).map(|id| item(id, 1, id as i32)).collect::<Vec<_>>();
    for row in &mut rows {
        row["categories"] = json!({"rooms":1,"build":2,"functions":[4,8],"room_types":16});
    }
    rows[1]["categories"]["functions"] = json!([4, 0]);
    rows[2]["categories"]["rooms"] = json!(3);
    rows[3]["categories"]["room_types"] = json!(48);
    rows[4]["categories"]["build"] = json!(16);
    let data = catalog(rows);
    let filtered = List::Filtered {
        include: Categories {
            buy: u32::MAX,
            build: 2,
            functions: [4, 8],
            rooms: 1,
            room_types: 16,
        },
        excluded_rooms: 2,
        excluded_types: 32,
    };
    assert_eq!(data.list(filtered), [1]);
    assert_eq!(data.list(List::Product(20)), [5]);
    assert_eq!(data.list(List::Product(4)), [4, 3, 2, 1]);
}

#[test]
fn hair_has_separate_hat_results_and_a_shared_limit_for_sets_and_parts() {
    let mut rows = (1..=8)
        .map(|id| item(id, if id < 3 { 4 } else { 2 }, id as i32))
        .collect::<Vec<_>>();
    for row in &mut rows {
        row["cas"] = json!({"body_part":1, "age_gender":0x1010, "outfits":3});
    }
    rows[5]["price"] = json!(100);
    rows[6]["cas"]["age_gender"] = json!(0x1210);
    rows[7]["cas"]["outfits"] = json!(4);
    let data = catalog(rows);
    let list = |hat| List::Cas {
        part: 1,
        outfits: 1,
        age_gender: 0x1110,
        limit: 8,
        hat,
    };
    assert_eq!(data.list(list(false)), [2, 5, 4]);
    assert_eq!(data.list(list(true)), [6]);
}

#[test]
fn menu_uses_descending_ids_on_ties_and_tns_uses_positive_order_numbers() {
    let mut rows = (1..=8)
        .map(|id| item(id, if id < 4 { 6 } else { 1 }, 3))
        .collect::<Vec<_>>();
    for (i, row) in rows.iter_mut().enumerate() {
        row["tns_single"] = json!(7 - i as i32);
        row["tns_list"] = json!(i);
        row["product_type"] = json!(build::FENCE);
    }
    let mut data = catalog(rows);
    assert_eq!(data.list(List::Product(8)), [1, 2, 3, 4, 5]);
    assert_eq!(data.list(List::MainMenu), [3, 2, 1]);
    assert_eq!(data.list(List::Single), [7]);
    assert_eq!(data.list(List::Multiple), [2, 3, 4, 5, 6]);
    data.viewed(2);
    data.viewed(2);
    assert_eq!(data.list(List::Multiple), [3, 4, 5, 6, 7]);
    assert_eq!(data.list(List::MainMenu), [3, 2, 1]);
}
