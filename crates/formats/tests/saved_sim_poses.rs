use oh_dbpf::Package;
use oh_formats::{lot, types};
use std::collections::BTreeSet;

#[test]
#[ignore = "requires the P01 Aurora Skies .nhd in OPENHOOD_TEST_NHD"]
fn reads_saved_sim_poses() -> Result<(), Box<dyn std::error::Error>> {
    let path = std::env::var_os("OPENHOOD_TEST_NHD").ok_or("set OPENHOOD_TEST_NHD")?;
    let package = Package::open(path)?;
    let mut sims = 0;
    let mut tracks = 0;
    let mut samples = 0;
    let mut mirrored = 0;
    let mut masks = BTreeSet::new();
    let mut clips = BTreeSet::new();
    for entry in package
        .entries()
        .iter()
        .filter(|entry| entry.tgi.type_id == types::LOT_OBJECTS && entry.tgi.group == 0)
    {
        let key = package
            .entries()
            .iter()
            .find(|key| {
                key.tgi.type_id == types::LOT_KEYS
                    && key.tgi.group == 0x00f0_b54d
                    && key.tgi.instance == entry.tgi.instance
            })
            .ok_or("placement key table")?;
        let key_bytes = package.read(key)?;
        let keys = lot::parse_key_table(&key_bytes)?;
        let data = package.read(entry)?;
        lot::parse_placements(&data)?.read_records(&keys, |row| {
            if row.sim_outfit_refs.is_none() {
                return;
            }
            sims += 1;
            tracks += row.animation_tracks.len();
            samples += row.animation_samples.len();
            assert!(row.animation_tracks.contains(&10_000));
            for priority in row.animation_tracks {
                let weight: f32 = row
                    .animation_samples
                    .iter()
                    .filter(|sample| sample.priority == priority)
                    .map(|sample| sample.weight)
                    .sum();
                assert!((weight - 1.).abs() < 1e-6, "missing pose on {priority}");
            }
            for sample in row.animation_samples {
                assert!(sample.seconds.is_finite());
                mirrored += u32::from(sample.mirrored);
                assert!(sample.weight > 0. && sample.weight <= 1.);
                assert_eq!(sample.clip.type_id, types::CLIP);
                clips.insert(sample.clip);
                masks.extend(sample.mask);
            }
        })?;
    }
    eprintln!(
        "sims={sims} tracks={tracks} active samples={samples} mirrored={mirrored} distinct clips={} masks={}",
        clips.len(),
        masks.len()
    );
    assert_eq!((clips.len(), masks.len()), (25, 1));
    assert_eq!((sims, tracks, samples), (54, 55, 56));
    Ok(())
}
