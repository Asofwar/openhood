use super::*;

fn units(word: &str) -> Vec<u16> {
    word.encode_utf16().collect()
}

fn key(instance: u64) -> Tgi {
    Tgi {
        type_id: oh_formats::types::CASP,
        group: 2,
        instance,
    }
}

#[test]
fn both_modes_preserve_first_part_order_and_keep_in_progress_queries_independent() {
    let mut index = Index::default();
    index.add(units("Soap"), key(8));
    index.add(units("soap"), key(8));
    index.add(units("HandSOAP"), key(4));
    index.add(units("SOAP"), key(4));
    index.add(units("Soapy"), key(6));
    let a = index.start(true, units("soAP"));
    let b = index.start(false, units("Soap"));
    assert_eq!(a >> 24, 0x35);
    assert_ne!(a, b);
    assert!(index.scan(a, || false));
    let search = &index.searches[&a];
    assert_eq!(search.matches, [0, 2]);
    assert_eq!(search.parts, [0, 1, 2]);
    assert_eq!(index.keywords[0].units, units("soap"));
    assert_eq!(index.parts, [key(8), key(4), key(6)]);
    assert!(index.searches[&b].parts.is_empty());
    index.end(a);
    index.add(units("soap"), key(11));
    assert!(index.scan(b, || false));
    assert_eq!(index.searches[&b].matches.len(), 3);
    assert_eq!(index.searches[&b].parts, [0, 1, 2]);
    index.end(b);
    index.add(units("soap"), key(11));
    assert_eq!(index.parts.len(), 4);
}

#[test]
fn time_slicing_visits_whole_prefix_buckets_and_keeps_completed_queries_stable() {
    let mut index = Index::default();
    index.add(units("Blue"), key(1));
    index.add(units("Bluebell"), key(2));
    index.add(units("Beta"), key(3));
    let id = index.start(false, units("e"));
    let mut visits = 0;
    assert!(!index.scan(id, || {
        visits += 1;
        visits > 1
    }));
    let q = &index.searches[&id];
    assert_eq!(q.cursor, 1);
    assert!(q.matches == [0, 1] || q.matches == [2]);
    assert!(index.scan(id, || false));
    assert!(index.scan(id, || true));
    assert_eq!(index.searches[&id].parts, [0, 1, 2]);
    assert_eq!(index.searches[&id].matches.len(), 3);
    index.end(id);
    assert!(index.scan(id, || true));
}

#[test]
fn active_searches_are_owned_by_one_index_and_freed_with_it() {
    let handle = create();
    let id = start(handle, false, None);
    assert_eq!(search(handle, id, 0.), 1);
    assert_eq!(count(handle, id, false), 0);
    assert_eq!(count(handle, id, true), 0);
    assert_eq!(part(handle, id, 0), [0; 72]);
    assert!(keyword(handle, id, 0).is_null());
    free(handle);
    assert_eq!(search(handle, id, 1.), 1);
    assert_eq!(start(handle, true, None), 0);
    end(handle, id);
    free(handle);
}
