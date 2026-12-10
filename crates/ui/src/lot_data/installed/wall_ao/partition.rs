use oh_dbpf::Tgi;
use oh_vfs::Vfs;

const WALL_STYLE: u32 = 0x9151_e6bc;
const FENCE: u32 = 0x0418_fe2a;
const POOL: u64 = 0xaccb_e77e_b1d1_8d97;
const FOUNTAIN: u64 = 0xe2e6_dc49_c73e_d2d5;
const PLATFORM: u64 = 0x2a6f_465f_137c_e4c0;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Partition {
    /// Directional mask before the placement-specific roof test.
    pub mask: u8,
    /// An attic can lose BlocksLight when either endpoint lacks roof coverage.
    pub attic: bool,
}

/// C59750 visits the per-level queue in insertion order (primary graph first,
/// platform graph second). 6A9500 sets or clears all seven bits for this
/// direction. Filtered styles never submit a write.
pub(super) fn overlay(previous: Option<Partition>, incoming: Option<Partition>) -> Option<Partition> {
    match incoming {
        Some(style) if style.mask == 0 => previous,
        value => value,
    }
}

/// Resolves the wall style actually submitted to the lot lighting solver.
/// Missing or unsupported resources leave the mask unknown. A known unbacked
/// fence is filtered out before the renderer constructs its partition queue.
pub(super) fn read(vfs: &Vfs, key: Tgi) -> Option<Partition> {
    let reference = vfs.get(&key)?;
    let data = vfs.read(&reference).ok()?;
    match key.type_id {
        WALL_STYLE => wall(&data, key),
        FENCE => match backing_wall(&data)? {
            Some(key) => {
                let backing = vfs.get(&key)?;
                wall(&vfs.read(&backing).ok()?, key)
            }
            None => Some(Partition::default()),
        },
        _ => None,
    }
}

fn word(data: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(*data.get(at..)?.first_chunk()?))
}

/// Catalog resources store the TGI list offset relative to byte eight.
fn split_catalog(data: &[u8]) -> Option<(&[u8], &[u8])> {
    let start = usize::try_from(word(data, 4)?).ok()?.checked_add(8)?;
    let (body, list) = data.split_at_checked(start)?;
    if body.len() < 12 || usize::try_from(word(data, 8)?).ok()? != list.len() {
        return None;
    }
    let count = usize::try_from(word(list, 0)?).ok()?;
    let entries = list.get(4..)?;
    (count.checked_mul(16)? == entries.len()).then_some((body, entries))
}

fn wall(data: &[u8], key: Tgi) -> Option<Partition> {
    if word(data, 0)? != 2 {
        return None;
    }
    let (body, _) = split_catalog(data)?;
    let fields = body.get(body.len().checked_sub(40)?..)?;
    let style = word(fields, 0)?;
    let kind = word(fields, 4)?;
    let flags = word(fields, 8)?;
    let span = word(fields, 12)?;
    // The startup queue filters by ShouldRender and partition type; the
    // lighting manager then tests the union of the four authored light flags.
    if kind != 0 || flags & 0x800 == 0 || flags & 0xe400 == 0 {
        return Some(Partition::default());
    }
    let attic = style == 2 && !(key.group == 0 && key.instance == PLATFORM);
    let mut mask = u8::from(flags & 0x400 != 0) | ((flags >> 12) as u8 & 0x0e);
    mask |= u8::from(attic) << 4;
    mask |= u8::from(span == 7) << 5;
    mask |= u8::from(key.group == 0 && matches!(key.instance, POOL | FOUNTAIN)) << 6;
    Some(Partition { mask, attic })
}

fn backing_wall(data: &[u8]) -> Option<Option<Tgi>> {
    let version = word(data, 0)?;
    let (body, entries) = split_catalog(data)?;
    // Before v8 a fence does not serialize a backing wall. In v8/v9 the
    // final u32 is the wall ordinal. V10 precedes the optional five-byte
    // RaiseFenceGeometryAboveWall + ordinal tail with HasWall.
    match version {
        6 | 7 => return Some(None),
        8 | 9 => {}
        10 => {
            // Identify both possible v10 layouts against their model ordinals,
            // snow fields and HasWall. The high byte of a wall ordinal is
            // commonly zero and is not itself a HasWall flag.
            match (
                fence_tail(body, entries, false),
                fence_tail(body, entries, true),
            ) {
                (true, false) => return Some(None),
                (false, true) => {}
                _ => return None,
            }
        }
        _ => return None,
    }
    let index = usize::try_from(word(body, body.len().checked_sub(4)?)?).ok()?;
    let entry = entries.get(index.checked_mul(16)?..)?.first_chunk::<16>()?;
    let type_id = word(entry, 0)?;
    if type_id != WALL_STYLE {
        return None;
    }
    Some(Some(Tgi {
        type_id,
        group: word(entry, 4)?,
        instance: u64::from_le_bytes(entry[8..].try_into().ok()?),
    }))
}

fn fence_tail(body: &[u8], entries: &[u8], has_wall: bool) -> bool {
    let len = if has_wall { 41 } else { 36 };
    let Some(tail) = body
        .len()
        .checked_sub(len)
        .and_then(|start| body.get(start..))
    else {
        return false;
    };
    let model = |at| {
        let index = word(tail, at)?;
        if index == u32::MAX {
            return Some(true);
        }
        Some(word(entries, usize::try_from(index).ok()?.checked_mul(16)?)? == 0x7368_84f1)
    };
    [0, 4, 8].into_iter().all(|at| model(at) == Some(true))
        && tail[16..19].iter().all(|&flag| flag <= 1)
        && [19, 23, 27, 31]
            .into_iter()
            .all(|at| word(tail, at).is_some_and(|v| f32::from_bits(v).is_finite()))
        && tail[35] == u8::from(has_wall)
        && (!has_wall || tail[36] <= 1)
}

#[cfg(test)]
mod tests {
    use super::*;
    use oh_vfs::Source;

    #[test]
    fn fence_wall_index_requires_the_right_type_and_a_complete_catalog() {
        let mut body = vec![0u8; 16];
        // Model, diagonal and post share one VPXY. The second key is the wall.
        let mut tail = [0u8; 41];
        tail[19..23].copy_from_slice(&1.0f32.to_le_bytes());
        tail[23..27].copy_from_slice(&1.0f32.to_le_bytes());
        tail[35] = 1;
        tail[37..].copy_from_slice(&1u32.to_le_bytes());
        body.extend(tail);
        let offset = (body.len() - 8) as u32;
        body[..4].copy_from_slice(&10u32.to_le_bytes());
        body[4..8].copy_from_slice(&offset.to_le_bytes());
        body[8..12].copy_from_slice(&36u32.to_le_bytes());
        body.extend(2u32.to_le_bytes());
        body.extend(0x7368_84f1_u32.to_le_bytes());
        body.extend([0; 12]);
        body.extend(WALL_STYLE.to_le_bytes());
        body.extend(3u32.to_le_bytes());
        body.extend(42u64.to_le_bytes());
        assert_eq!(
            backing_wall(&body),
            Some(Some(Tgi {
                type_id: WALL_STYLE,
                group: 3,
                instance: 42,
            }))
        );
        for len in 0..body.len() {
            assert_eq!(backing_wall(&body[..len]), None);
        }
        let end = body.len();
        body[end - 16..end - 12].copy_from_slice(&FENCE.to_le_bytes());
        assert_eq!(backing_wall(&body), None);
    }

    #[test]
    #[ignore = "requires the original base game and installed EP6 patch catalog"]
    fn resolves_saved_aurora_partition_catalog_masks() {
        let root = std::path::PathBuf::from(std::env::var_os("OPENHOOD_GAME_DIR").unwrap());
        let shared = root.join("GameData/Shared");
        let vfs = Vfs::new(vec![
            Source::new(shared.join("Packages/DeltaBuild0.package"), 0),
            Source::new(shared.join("DeltaPackages/p12/DeltaBuild_p12.package"), 1),
        ])
        .unwrap();
        let key = |type_id, group, instance| Tgi {
            type_id,
            group,
            instance,
        };
        for (style, expected) in [
            (0xb76d_4997_a19d_6098, 0x0f),
            (0x41b3_4acd_2ebe_b4ce, 0x0f),
            (POOL, 0x4f),
            (PLATFORM, 0x0e),
            (0xc8fb_cfc5_30f5_246a, 0x1f),
        ] {
            assert_eq!(
                read(&vfs, key(WALL_STYLE, 0, style)).unwrap().mask,
                expected
            );
        }
        // The base-game half-wall fence resolves a shared span-seven CWST.
        assert_eq!(
            read(&vfs, key(FENCE, 0, 0xaea2_2b2b_c2d2_228d))
                .unwrap()
                .mask,
            0x2f
        );
        assert_eq!(
            read(&vfs, key(FENCE, 0x5800_0000, 0x7b55_3978_9686_ff0e)),
            Some(Partition::default())
        );
        assert_eq!(read(&vfs, key(FENCE, 0, 0x7b55_3978_9686_ff0e)), None);
    }
}
