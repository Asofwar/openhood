use oh_formats::motive_tuning::parse_motives;
use proptest::prelude::*;

#[test]
fn reads_only_unqualified_motives_and_valid_numeric_fields() {
    let input = br#"<?xml version="1.0" encoding="utf-8"?>
<Motives>
    <Motive>
        <Tuning kind="Energy" ageSpecificity="All" traitSpecificity="Unknown"
                initialMin="36" initialMax="50" decayValue="bad" unused="42"/>
        <Tuning kind="Energy" ageSpecificity="All" traitSpecificity="Unknown"
                speciesSpecificity="Dog" initialMin="97" initialMax="99"/>
    </Motive>
    <Motive>
        <Tuning kind="Fun" ageSpecificity="All" traitSpecificity="Unknown"
                initialMin="-20" initialMax="-10" decayValue="3.5"/>
        <Tuning kind="Fun" ageSpecificity="All" traitSpecificity="Unknown"
                codeVersions="EP8" initialMin="80" initialMax="88"/>
    </Motive>
</Motives>"#;
    let result = parse_motives(input).unwrap();
    let energy = result.energy.unwrap();
    assert_eq!(energy.initial_min, Some(36.0));
    assert_eq!(energy.initial_max, Some(50.0));
    assert_eq!(energy.decay_value, None);
    let engagement = result.engagement.unwrap();
    assert_eq!(engagement.initial_min, Some(-20.0));
    assert_eq!(engagement.initial_max, Some(-10.0));
    assert_eq!(engagement.decay_value, Some(3.5));
}

#[test]
fn rejects_malformed_documents_and_external_entities() {
    for input in [
        "<Motives><Motive></Motives>",
        "<Motives/><Motives/>",
        "<![CDATA[unexpected]]><Motives/>",
        "<!DOCTYPE Motives [<!ENTITY source SYSTEM 'file:///local.xml'>]><Motives>&source;</Motives>",
    ] {
        assert!(parse_motives(input.as_bytes()).is_err());
    }
}

proptest! {
    #[test]
    fn arbitrary_bytes_do_not_panic(input in prop::collection::vec(any::<u8>(), 0..4096)) {
        let _ = parse_motives(&input);
    }
}
