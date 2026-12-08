use oh_assets::animation::find_clip;
use oh_dbpf::{PackageWriter, Tgi};
use oh_formats::types;
use oh_vfs::{Source, Vfs};

#[test]
fn finds_an_exact_embedded_clip_name_even_with_an_alternate_key() -> anyhow::Result<()> {
    let name = b"a_Walk_Test\0";
    let mut section = vec![0; 48];
    section[..8].copy_from_slice(b"_pilC3S_");
    section[8..12].copy_from_slice(&2u32.to_le_bytes());
    section[40..44].copy_from_slice(&48u32.to_le_bytes());
    section[44..48].copy_from_slice(&(48 + name.len() as u32).to_le_bytes());
    section.extend(name);
    let mut data = vec![0; 56];
    data[8..12].copy_from_slice(&(section.len() as u32).to_le_bytes());
    data[12..16].copy_from_slice(&44u32.to_le_bytes());
    data.extend(section);

    let root = tempfile::tempdir()?;
    let path = root.path().join("clips.package");
    let key = Tgi {
        group: 8,
        type_id: types::CLIP,
        instance: 1,
    };
    let mut package = PackageWriter::new();
    package.add(key, &data, true)?;
    std::fs::write(&path, package.finish()?)?;
    let vfs = Vfs::new(vec![Source::new(path, 0)])?;
    assert_eq!(
        find_clip(&vfs, "A_walk_test").map(|entry| entry.tgi()),
        Some(key)
    );
    assert!(find_clip(&vfs, "a_walk").is_none());
    Ok(())
}
