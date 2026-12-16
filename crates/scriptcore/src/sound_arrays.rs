//! Script sound arrays (`SoundArray`): up to eight object sounds, one per
//! object, started together under one ID and changed as a set. Music
//! objects use them for a band's instruments, karaoke parts, a DJ deck and
//! a singer's song.
//!
//! See `docs/scriptcore/Audio.md`, «Массивы звуков».

#![cfg_attr(not(native_stubs), allow(dead_code))]

/// `Audio_StartSoundArrayImpl`, called by OpenHood's compat layer with the
/// object IDs as a plain array: label, comma-joined event names and
/// `count` IDs.
#[cfg(native_stubs)]
#[allow(unsafe_code)]
#[no_mangle]
pub unsafe extern "system" fn oh_audio_start_sound_array(
    label: *const u16,
    names: *const u16,
    objects: *const u64,
    count: i32,
) -> u32 {
    let Some((names, objects)) = (unsafe { arguments(names, objects, count) }) else {
        return 0;
    };
    let label = unsafe { wide(label) }.unwrap_or_default();
    crate::saved_native_reader::sound_arrays::start(&label, &names, &objects)
}

/// `Audio_UpdateSoundArrayImpl`, called like [`oh_audio_start_sound_array`].
#[cfg(native_stubs)]
#[allow(unsafe_code)]
#[no_mangle]
pub unsafe extern "system" fn oh_audio_update_sound_array(
    id: u32,
    names: *const u16,
    objects: *const u64,
    count: i32,
) -> i32 {
    let Some((names, objects)) = (unsafe { arguments(names, objects, count) }) else {
        return 1;
    };
    i32::from(crate::saved_native_reader::sound_arrays::update(
        id, &names, &objects,
    ))
}

#[cfg(native_stubs)]
#[allow(unsafe_code)]
unsafe fn arguments(
    names: *const u16,
    objects: *const u64,
    count: i32,
) -> Option<(String, Vec<u64>)> {
    let count = usize::try_from(count).ok()?;
    let names = unsafe { wide(names) }?;
    if objects.is_null() {
        return (count == 0).then(|| (names, Vec::new()));
    }
    let objects = (0..count)
        .map(|i| unsafe { objects.add(i).read_unaligned() })
        .collect();
    Some((names, objects))
}

/// A NUL-terminated UTF-16 string, read up to 4096 units.
#[cfg(native_stubs)]
#[allow(unsafe_code)]
unsafe fn wide(pointer: *const u16) -> Option<String> {
    if pointer.is_null() {
        return None;
    }
    let mut units = Vec::new();
    for offset in 0..4096 {
        let unit = unsafe { pointer.add(offset).read_unaligned() };
        if unit == 0 {
            break;
        }
        units.push(unit);
    }
    Some(String::from_utf16_lossy(&units))
}

/// # Safety
/// The alias borrows UTF-16 text and the counted slot-marshaler buffer.
#[cfg(native_stubs)]
#[allow(unsafe_code)]
pub(crate) unsafe fn start(
    label: *const u16,
    names: *const u16,
    objects: *const std::ffi::c_void,
) -> u32 {
    // SAFETY: All three pointers belong to the live call.
    let (label, names, ids) =
        unsafe { (wide(label), wide(names), crate::native::object_ids(objects)) };
    let Some(Some(ids)) = ids else {
        return 0;
    };
    crate::saved_native_reader::sound_arrays::start(
        &label.unwrap_or_default(),
        &names.unwrap_or_default(),
        &ids,
    )
}

/// # Safety
/// Like start, the input is the custom counted array, never a SAFEARRAY.
#[cfg(native_stubs)]
#[allow(unsafe_code)]
pub(crate) unsafe fn update(id: u32, names: *const u16, objects: *const std::ffi::c_void) -> i8 {
    // SAFETY: The call lends both buffers exclusively for this read.
    let (names, ids) = unsafe { (wide(names), crate::native::object_ids(objects)) };
    let Some(ids) = ids else {
        return 1;
    };
    i8::from(crate::saved_native_reader::sound_arrays::update(
        id,
        &names.unwrap_or_default(),
        &ids.unwrap_or_default(),
    ))
}

/// Most children an array takes.
pub(crate) const MAX_CHILDREN: usize = 8;

/// The original imports use a SAFEARRAY of UInt64 and skip runs of
/// commas when looking for the next event. Keep only the requested
/// children. The mixer must never run while caller storage is locked.
#[cfg(native_stubs)]
#[allow(unsafe_code)]
unsafe fn original_arguments(
    names: *const u16,
    objects: *mut std::ffi::c_void,
) -> Option<(String, Vec<u64>)> {
    // SAFETY: the caller borrows both arguments until the import returns.
    let objects = unsafe {
        crate::native::safearray::with_ref::<u64, _>(objects, |ids| {
            (1..=MAX_CHILDREN)
                .contains(&ids.len())
                .then(|| ids.to_vec())
        })
    }??;
    let names = unsafe { wide(names) }?;
    let events: Vec<_> = names
        .split(',')
        .filter(|s| !s.is_empty())
        .take(objects.len())
        .collect();
    (events.len() == objects.len()).then(|| (events.join(","), objects))
}

/// Start a group from borrowed UTF-16 strings and an Automation ID array.
#[cfg(native_stubs)]
#[allow(unsafe_code)]
pub(crate) unsafe fn start_original(
    label: *const u16,
    names: *const u16,
    objects: *mut std::ffi::c_void,
) -> u32 {
    let Some((names, objects)) = (unsafe { original_arguments(names, objects) }) else {
        return 0;
    };
    let label = unsafe { wide(label) }.unwrap_or_default();
    crate::saved_native_reader::sound_arrays::start(&label, &names, &objects)
}

/// Reject malformed groups before the existing mixer processes the update.
#[cfg(native_stubs)]
#[allow(unsafe_code)]
pub(crate) unsafe fn update_original(
    id: u32,
    names: *const u16,
    objects: *mut std::ffi::c_void,
) -> i8 {
    if id == 0 {
        return 0;
    }
    let Some((names, objects)) = (unsafe { original_arguments(names, objects) }) else {
        return 0;
    };
    i8::from(crate::saved_native_reader::sound_arrays::update(
        id, &names, &objects,
    ))
}

/// The children the script asks for: event names joined by commas, paired
/// in order with the object IDs. `None` without children, with more than
/// [`MAX_CHILDREN`], or with fewer names than objects.
pub(crate) fn children(names: &str, objects: &[u64]) -> Option<Vec<(u64, String)>> {
    if objects.is_empty() || objects.len() > MAX_CHILDREN {
        return None;
    }
    let names: Vec<&str> = names.split(',').collect();
    if names.len() < objects.len() {
        return None;
    }
    Some(
        objects
            .iter()
            .zip(names)
            .map(|(&object, name)| (object, name.to_owned()))
            .collect(),
    )
}

/// How an update changes the playing set.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Change {
    /// More children than the array had: stop every voice and start anew.
    Rebuild,
    /// Keep the children at these positions of the current set, stop the
    /// rest, and start these new children.
    Edit {
        keep: Vec<usize>,
        start: Vec<(u64, String)>,
    },
}

/// Compares the current children with the requested ones. A child stays
/// when the new set has the same event on the same object.
pub(crate) fn change(current: &[(u64, String)], requested: Vec<(u64, String)>) -> Change {
    if requested.len() > current.len() {
        return Change::Rebuild;
    }
    let mut keep = Vec::new();
    let mut start = Vec::new();
    for child in requested {
        match current
            .iter()
            .enumerate()
            .position(|(index, existing)| *existing == child && !keep.contains(&index))
        {
            Some(index) => keep.push(index),
            None => start.push(child),
        }
    }
    keep.sort_unstable();
    Change::Edit { keep, start }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(native_stubs)]
    #[allow(unsafe_code)]
    #[test]
    fn original_arrays_require_one_nonempty_name_per_64_bit_object() {
        use crate::native::safearray;
        let objects = safearray::allocate(&[u64::MAX, 1u64 << 41]).unwrap();
        let wrong = safearray::allocate(&[0i64]).unwrap();
        let many = safearray::allocate(&[1u64; MAX_CHILDREN + 1]).unwrap();
        let names: Vec<_> = ",a,,b,c\0".encode_utf16().collect();
        let short: Vec<_> = "a,,\0".encode_utf16().collect();
        // SAFETY: the test owns the arrays and both terminated UTF-16 strings.
        unsafe {
            assert_eq!(
                original_arguments(names.as_ptr(), objects),
                Some(("a,b".to_owned(), vec![u64::MAX, 1u64 << 41]))
            );
            assert_eq!(update_original(0, names.as_ptr(), objects), 0);
            assert_eq!(update_original(1, short.as_ptr(), objects), 0);
            assert_eq!(update_original(1, names.as_ptr(), wrong), 0);
            assert_eq!(start_original(std::ptr::null(), names.as_ptr(), many), 0);
            safearray::release(objects).unwrap();
            safearray::release(wrong).unwrap();
            safearray::release(many).unwrap();
        }
    }

    fn set(items: &[(u64, &str)]) -> Vec<(u64, String)> {
        items.iter().map(|&(o, n)| (o, n.to_owned())).collect()
    }

    #[test]
    fn names_pair_with_objects_within_the_limits() {
        assert_eq!(children("a,b,c", &[1, 2]), Some(set(&[(1, "a"), (2, "b")])));
        assert_eq!(children("a", &[1, 2]), None);
        assert_eq!(children("a", &[]), None);
        assert_eq!(children(&"x,".repeat(9), &[1; 9]), None);
    }

    #[test]
    fn a_larger_set_rebuilds_and_a_smaller_one_keeps_matching_children() {
        let current = set(&[(1, "intro_a"), (2, "intro_b")]);
        assert_eq!(
            change(&current, set(&[(1, "x"), (2, "y"), (3, "z")])),
            Change::Rebuild
        );
        assert_eq!(
            change(&current, set(&[(2, "intro_b"), (1, "verse_a")])),
            Change::Edit {
                keep: vec![1],
                start: set(&[(1, "verse_a")]),
            }
        );
        assert_eq!(
            change(&current, set(&[(1, "intro_a")])),
            Change::Edit {
                keep: vec![0],
                start: Vec::new(),
            }
        );
    }
}
