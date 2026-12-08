use oh_dbpf::Tgi;
use oh_formats::{clip, types};
use oh_vfs::{ResourceRef, Vfs};

pub(crate) fn name_instance(name: &str) -> u64 {
    name.bytes().fold(0xcbf2_9ce4_8422_2325u64, |hash, byte| {
        hash.wrapping_mul(0x0100_0000_01b3) ^ u64::from(byte.to_ascii_lowercase())
    })
}

/// Finds an exact embedded CLIP name, ignoring ASCII case. The normal group-zero
/// instance is checked first, then the remaining winning CLIP records.
pub fn find_clip(vfs: &Vfs, name: &str) -> Option<ResourceRef> {
    let instance = name_instance(name) & 0x7fff_ffff_ffff_ffff;
    let key = Tgi {
        type_id: types::CLIP,
        group: 0,
        instance,
    };
    let matches = |entry: &ResourceRef| {
        vfs.read(entry).is_ok_and(|data| {
            clip::name(&data).is_ok_and(|candidate| candidate.eq_ignore_ascii_case(name))
        })
    };
    vfs.get(&key).filter(matches).or_else(|| {
        vfs.iter_type(types::CLIP)
            .filter(|entry| entry.tgi() != key)
            .find(matches)
    })
}
