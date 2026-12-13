//! Composite JAZZ parameter names. See docs/scriptcore/SACS.md.

/// The C locale folds ASCII uppercase letters only. The hash consumes one
/// unsigned UTF-16 unit per step, including each half of a surrogate pair.
fn hash(prefix: Option<&[u16]>, name: Option<&[u16]>) -> u32 {
    let separator = prefix.map(|_| u16::from(b':'));
    prefix
        .unwrap_or_default()
        .iter()
        .copied()
        .chain(separator)
        .chain(name.unwrap_or_default().iter().copied())
        .fold(0x811c_9dc5u32, |hash, unit| {
            let folded = u8::try_from(unit).map_or(unit, |b| u16::from(b.to_ascii_lowercase()));
            hash.wrapping_mul(0x0100_0193) ^ u32::from(folded)
        })
}

/// Each non-null string must remain readable through its UTF-16 terminator.
#[cfg(native_stubs)]
pub(crate) unsafe fn set(handle: u32, prefix: *const u16, name: *const u16, value: u32) {
    crate::saved_native_reader::with_driver(handle, |driver| {
        let prefix = unsafe { crate::native::read_string(prefix, usize::MAX) };
        let name = unsafe { crate::native::read_string(name, usize::MAX) };
        driver.set_param(hash(prefix.as_deref(), name.as_deref()), value);
    });
}

/// String values in this overload are hashed, including numeric-looking text.
/// Each non-null string must remain readable through its UTF-16 terminator.
#[cfg(native_stubs)]
pub(crate) unsafe fn set_string(
    handle: u32,
    prefix: *const u16,
    name: *const u16,
    value: *const u16,
) {
    let value = unsafe { crate::native::read_string(value, usize::MAX) };
    unsafe { set(handle, prefix, name, hash(None, value.as_deref())) };
}

#[cfg(test)]
mod tests {
    use super::hash;

    #[test]
    fn null_prefix_omits_the_separator_but_an_empty_prefix_keeps_it() {
        let age: Vec<_> = "AgE".encode_utf16().collect();
        let x = [u16::from(b'X')];
        assert_eq!(hash(Some(&x), Some(&age)), 0x1dc8_5dfc);
        assert_eq!(hash(None, Some(&age)), 0x489c_3762);
        assert_eq!(hash(Some(&[]), Some(&age)), 0x024a_6942);
        assert_eq!(hash(Some(&x), None), 0x5977_091f);
        assert_eq!(hash(None, None), 0x811c_9dc5);
        assert_eq!(hash(Some(&x), Some(&[0xc4])), 0xf563_5b09);
    }
}
