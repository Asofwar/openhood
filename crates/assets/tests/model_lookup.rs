//! How an object that names its model by a base key is followed.

use anyhow::Result;
use oh_assets::catalog::{visit_model_lods, Catalog};
use oh_dbpf::{PackageWriter, Tgi};
use oh_formats::types;
use oh_vfs::{Source, Vfs};

/// A table of keys after its body, as an OBJK and a VPXY hold it.
fn keyed(version: u32, body: &[u8], key: Tgi) -> Vec<u8> {
    let mut bytes = Vec::new();
    for word in [version, 4 + body.len() as u32, 4 + 16] {
        bytes.extend(word.to_le_bytes());
    }
    bytes.extend(body);
    for word in [1, key.type_id, key.group] {
        bytes.extend(word.to_le_bytes());
    }
    bytes.extend(key.instance.to_le_bytes());
    bytes
}

/// The patches of the first expansion name the visual of an object by the key
/// of the base game, although the resource lies in the paired group.
#[test]
fn a_model_named_by_a_base_key_is_found_in_the_paired_group() -> Result<()> {
    let base = |type_id, group: u32| Tgi {
        type_id,
        group,
        instance: 0x12,
    };
    let stored = |type_id, group: u32| Tgi {
        type_id,
        group: group | 0x0800_0000,
        instance: 0x0800_0012,
    };
    let objk = Tgi {
        type_id: types::OBJK,
        group: 0x0800_0000,
        instance: 1,
    };
    let model = base(types::MLOD, 0);

    let object = b"\x00\x01\x08\x00\x00\x00modelKey\x01\x00\x00\x00\x00\x00";
    let mut proxy = b"VPXY".to_vec();
    let mut body = vec![1, 1];
    body.extend([0; 34]);
    proxy.extend(keyed(4, &body, model));
    let mut writer = PackageWriter::new();
    writer.add(objk, &keyed(7, object, base(types::VPXY, 1)), false)?;
    writer.add(stored(types::VPXY, 1), &proxy, false)?;
    writer.add(stored(types::MLOD, 0), b"no mesh", false)?;
    let root = tempfile::tempdir()?;
    let path = root.path().join("expansion.package");
    std::fs::write(&path, writer.finish()?)?;

    let vfs = Vfs::new(vec![Source::new(path, 0)])?;
    assert_eq!(Catalog::new(&vfs, 0)?.model_keys(objk), [model]);
    // The model is there: only its bytes are refused.
    let error = visit_model_lods(&vfs, model, |_| {}).unwrap_err();
    assert!(!error.to_string().contains("missing"), "{error:#}");
    Ok(())
}
