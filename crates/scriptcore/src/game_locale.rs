//! The installed game's language, as its installer records it.

use std::ffi::OsString;
use std::os::windows::ffi::{OsStrExt, OsStringExt};

const HKEY_LOCAL_MACHINE: isize = 0x8000_0002_u32 as i32 as isize;
const RRF_RT_REG_SZ: u32 = 0x0000_0002;
const RRF_SUBKEY_WOW6432KEY: u32 = 0x0002_0000;

#[link(name = "advapi32")]
extern "system" {
    fn RegGetValueW(
        key: isize,
        subkey: *const u16,
        value: *const u16,
        flags: u32,
        kind: *mut u32,
        data: *mut u16,
        bytes: *mut u32,
    ) -> i32;
}

fn wide(text: &str) -> Vec<u16> {
    std::ffi::OsStr::new(text)
        .encode_wide()
        .chain([0])
        .collect()
}

/// Reads a string value from the 32-bit view of `HKEY_LOCAL_MACHINE`.
#[allow(unsafe_code)]
fn registry_string(subkey: &str, value: &str) -> Option<String> {
    let (subkey, value) = (wide(subkey), wide(value));
    let mut data = [0u16; 64];
    let mut bytes = u32::try_from(std::mem::size_of_val(&data)).ok()?;
    let status = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            subkey.as_ptr(),
            value.as_ptr(),
            RRF_RT_REG_SZ | RRF_SUBKEY_WOW6432KEY,
            std::ptr::null_mut(),
            data.as_mut_ptr(),
            &mut bytes,
        )
    };
    if status != 0 {
        return None;
    }
    let units = usize::try_from(bytes).ok()? / 2;
    let text = data.get(..units)?;
    let end = text
        .iter()
        .position(|&unit| unit == 0)
        .unwrap_or(text.len());
    OsString::from_wide(&text[..end]).into_string().ok()
}

/// `OPENHOOD_LOCALE`, then the installer's `Locale` value, then `en-US`.
pub(crate) fn configured() -> String {
    if let Some(locale) = std::env::var_os("OPENHOOD_LOCALE")
        .and_then(|value| value.into_string().ok())
        .filter(|value| !value.is_empty())
    {
        return locale;
    }
    [
        "SOFTWARE\\Sims(Steam)\\The Sims 3",
        "SOFTWARE\\Sims\\The Sims 3",
    ]
    .into_iter()
    .find_map(|key| registry_string(key, "Locale"))
    .filter(|value| !value.is_empty())
    .unwrap_or_else(|| "en-US".to_owned())
}
