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

/// The locale string service keeps (`0x59C430`): ASCII letters lowered and
/// at most five UTF-16 units, as `LocalizedStringService_GetLocale`
/// (`0x59C890`) returns it.
pub(crate) fn service_locale(configured: &str) -> Vec<u16> {
    configured
        .encode_utf16()
        .take(5)
        .map(|unit| {
            u8::try_from(unit)
                .map(|byte| u16::from(byte.to_ascii_lowercase()))
                .unwrap_or(unit)
        })
        .collect()
}

/// The logo suffix of a service locale: `0x59B390` for the base game and
/// `0x59B860` for expansion logos. An unlisted locale falls back to `en_us`.
pub(crate) fn logo_suffix(locale: &str, expansion: bool) -> &'static str {
    match locale {
        "zh-cn" | "zh-sg" => "zh_cn",
        "zh-hk" | "zh-tw" => "zh_tw",
        "ja-jp" => "ja_jp",
        "th-th" => "th_th",
        "nl-nl" | "nl-be" => "nl_nl",
        "de-de" | "de-at" | "de-ch" => "de_de",
        "fr-fr" | "fr-be" | "fr-ca" | "fr-ch" => "fr_fr",
        "es-es" => "es_es",
        "pt-pt" if !expansion => "pt_br",
        _ if !expansion => "en_us",
        "it-it" | "it-ch" => "it_it",
        "sv-se" | "sv-fi" => "sv_se",
        "da-dk" => "da_dk",
        "no-no" => "no_no",
        "fi-fi" => "fi_fi",
        "hu-hu" => "hu_hu",
        "cs-cz" => "cs_cz",
        "el-gr" => "el_gr",
        "pt-br" => "pt_br",
        "es-mx" => "es_mx",
        "pt-pt" => "pt_pt",
        "ko-kr" => "ko_kr",
        "ru-ru" => "ru_ru",
        "pl-pl" => "pl_pl",
        _ => "en_us",
    }
}

fn managed(units: &[u16]) -> *mut std::ffi::c_void {
    crate::resources::task_string(units, 0u16).map_or(std::ptr::null_mut(), |value| value.cast())
}

/// `LocalizedStringService_GetLocale`.
pub(crate) fn locale() -> *mut std::ffi::c_void {
    managed(&service_locale(&configured()))
}

/// `LocalizedStringService_GetLocalizedLogoSuffix` and its `EP` variant.
pub(crate) fn localized_logo_suffix(expansion: bool) -> *mut std::ffi::c_void {
    let locale = String::from_utf16_lossy(&service_locale(&configured()));
    let suffix = logo_suffix(&locale, expansion);
    managed(&suffix.encode_utf16().collect::<Vec<_>>())
}

#[cfg(test)]
mod tests {
    use super::{logo_suffix, service_locale};

    #[test]
    fn the_service_keeps_five_lowered_units_of_the_locale() {
        assert_eq!(String::from_utf16_lossy(&service_locale("ru-RU")), "ru-ru");
        assert_eq!(
            String::from_utf16_lossy(&service_locale("EN-US-x")),
            "en-us"
        );
        assert_eq!(String::from_utf16_lossy(&service_locale("Ñb")), "Ñb");
    }

    #[test]
    fn logo_suffixes_follow_the_two_tables() {
        for (locale, base, expansion) in [
            ("en-us", "en_us", "en_us"),
            ("en-gb", "en_us", "en_us"),
            ("is-is", "en_us", "en_us"),
            ("ru-ru", "en_us", "ru_ru"),
            ("ko-kr", "en_us", "ko_kr"),
            ("it-ch", "en_us", "it_it"),
            ("sv-fi", "en_us", "sv_se"),
            ("pt-pt", "pt_br", "pt_pt"),
            ("pt-br", "en_us", "pt_br"),
            ("es-mx", "en_us", "es_mx"),
            ("zh-sg", "zh_cn", "zh_cn"),
            ("zh-hk", "zh_tw", "zh_tw"),
            ("fr-ca", "fr_fr", "fr_fr"),
            ("de-at", "de_de", "de_de"),
            ("nl-be", "nl_nl", "nl_nl"),
            ("ja-jp", "ja_jp", "ja_jp"),
            ("th-th", "th_th", "th_th"),
            ("es-es", "es_es", "es_es"),
            ("tr-tr", "en_us", "en_us"),
        ] {
            assert_eq!(logo_suffix(locale, false), base, "{locale}");
            assert_eq!(logo_suffix(locale, true), expansion, "{locale}");
        }
    }
}
