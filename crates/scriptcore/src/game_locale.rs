//! The installed game's language, as its installer records it.

use std::ffi::OsString;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::sync::{Arc, LazyLock, OnceLock, RwLock};

const HKEY_LOCAL_MACHINE: isize = 0x8000_0002_u32 as i32 as isize;
const RRF_RT_REG_SZ: u32 = 0x0000_0002;
const RRF_SUBKEY_WOW6432KEY: u32 = 0x0002_0000;

#[link(name = "advapi32")]
extern "system" {
    fn RegOpenKeyExW(
        key: isize,
        path: *const u16,
        options: u32,
        access: u32,
        result: *mut isize,
    ) -> i32;
    fn RegCloseKey(key: isize) -> i32;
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

/// Steam 1.67 checks the existence of the 32-bit registration subkey.
/// The registration value itself is never queried.
#[allow(unsafe_code)]
pub(crate) fn valid_installation() -> i8 {
    if !crate::device_config::state::config_flag("InstallationRequired", true) {
        return 1;
    }
    let key = wide(r"SOFTWARE\Electronic Arts\Sims(Steam)\The Sims 3\ergc");
    let mut opened = 0;
    const READ_32: u32 = 0x20019 | 0x200;
    // SAFETY: Key is terminated, output is writable, only close successful opens.
    if unsafe { RegOpenKeyExW(HKEY_LOCAL_MACHINE, key.as_ptr(), 0, READ_32, &mut opened) } != 0 {
        return 0;
    }
    unsafe { RegCloseKey(opened) };
    1
}

/// Reads one machine preference as stored by a 32-bit installer.
#[allow(unsafe_code)]
pub(crate) fn registry_dword(subkey: &str, value: &str) -> Option<u32> {
    const RRF_RT_REG_DWORD: u32 = 0x10;
    let (subkey, value) = (wide(subkey), wide(value));
    let mut word = 0u32;
    let mut bytes = 4;
    // SAFETY: both strings are terminated. The output holds a DWORD.
    let status = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            subkey.as_ptr(),
            value.as_ptr(),
            RRF_RT_REG_DWORD | RRF_SUBKEY_WOW6432KEY,
            std::ptr::null_mut(),
            std::ptr::from_mut(&mut word).cast(),
            &mut bytes,
        )
    };
    (status == 0 && bytes == 4).then_some(word)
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
fn installed_locale() -> String {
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

/// Readers retain a single locale and its tables for the whole lookup.
/// A change does not wait for outstanding reads or hold a lock during VFS I/O.
struct Service {
    locale: String,
    strings: OnceLock<LocalizedStrings>,
}

impl Service {
    fn new(locale: String) -> Self {
        Self {
            locale,
            strings: OnceLock::new(),
        }
    }

    fn name(&self) -> String {
        String::from_utf16_lossy(&service_locale(&self.locale))
    }

    fn strings(&self) -> Option<&LocalizedStrings> {
        if let Some(loaded) = self.strings.get() {
            return Some(loaded);
        }
        let vfs = crate::resources::player_vfs().ok()?;
        Some(
            self.strings
                .get_or_init(|| LocalizedStrings::from_vfs(&self.name(), vfs)),
        )
    }

    fn select(current: &mut Arc<Self>, requested: Option<&[u16]>) {
        let requested = requested.map_or_else(|| "en-us".to_owned(), String::from_utf16_lossy);
        if locale_index(&current.name()) != locale_index(&requested.to_ascii_lowercase()) {
            *current = Arc::new(Self::new(String::from_utf16_lossy(&service_locale(
                &requested,
            ))));
        }
    }
}

static ACTIVE: LazyLock<RwLock<Arc<Service>>> =
    LazyLock::new(|| RwLock::new(Arc::new(Service::new(installed_locale()))));

fn active() -> Arc<Service> {
    ACTIVE
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone()
}

pub(crate) fn configured() -> String {
    active().locale.clone()
}

pub(crate) fn change_locale(locale: Option<Vec<u16>>) {
    let mut active = ACTIVE
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    Service::select(&mut active, locale.as_deref());
}

/// `LocalizedStringService_GetLocale` returns up to five UTF-16 units of
/// the configured locale with ASCII letters converted to lowercase.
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

/// Selects a logo suffix from the base game or expansion locale list.
/// Both lists fall back to `en_us` for unlisted locales.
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

/// The high byte of a string key indexes this ordered list of service locales.
const LOCALES: [&str; 23] = [
    "en-us", "zh-cn", "zh-tw", "cs-cz", "da-dk", "nl-nl", "fi-fi", "fr-fr", "de-de", "el-gr",
    "hu-hu", "it-it", "ja-jp", "ko-kr", "no-no", "pl-pl", "pt-pt", "pt-br", "ru-ru", "es-es",
    "es-mx", "sv-se", "th-th",
];

/// Returns the locale index, defaulting to 0 for an unlisted locale.
fn locale_index(locale: &str) -> u8 {
    LOCALES
        .iter()
        .position(|&listed| listed == locale)
        .map_or(0, |index| index as u8)
}

/// Selects the locale to search after the active locale's own tables.
fn fallback_locale(locale: &str) -> &str {
    match locale {
        "es-mx" => "es-es",
        "zh-cn" | "zh-tw" | "ja-jp" | "ko-kr" => "en-us",
        other => other,
    }
}

/// The string tables of the service locale, merged in lookup order.
pub(crate) struct LocalizedStrings {
    /// The first nonempty string of each key and whether the first table
    /// held it.
    strings: std::collections::HashMap<u64, (bool, String)>,
    japanese: bool,
}

impl LocalizedStrings {
    /// Keeps the first nonempty value per key. The service supplies the
    /// active locale's tables before the fallback tables.
    pub(crate) fn new<'a>(
        locale: &str,
        tables: impl IntoIterator<Item = &'a oh_formats::stbl::StringTable>,
    ) -> Self {
        let mut strings = std::collections::HashMap::new();
        for (index, table) in tables.into_iter().enumerate() {
            for (key, text) in table.iter().filter(|(_, text)| !text.is_empty()) {
                strings
                    .entry(key)
                    .or_insert_with(|| (index == 0, text.to_owned()));
            }
        }
        Self {
            strings,
            japanese: locale == "ja-jp",
        }
    }

    /// Returns an empty string for a missing key. Outside Japanese, values
    /// from tables after the first use `(C)` for the copyright sign.
    pub(crate) fn text(&self, key: u64) -> String {
        match self.strings.get(&key) {
            Some((true, text)) => text.clone(),
            Some((false, text)) if self.japanese => text.clone(),
            Some((false, text)) => text.replace('\u{a9}', "(C)"),
            None => String::new(),
        }
    }

    /// The layout reader uses the native string lookup. It expands the
    /// line-break and non-breaking-space escapes stored in STBL.
    pub(crate) fn layout_text(&self, key: u64) -> String {
        let Some((first, text)) = self.strings.get(&key) else {
            return String::new();
        };
        let text = text.replace("\\n", "\n").replace("\\^", "\u{a0}");
        if !first && self.japanese {
            text.replace('©', "(C)")
        } else {
            text
        }
    }
}

/// Computes a 64-bit FNV-1 hash over UTF-16 units. Lowercasing follows
/// CRT `towlower` in the C locale, which changes only `A` through `Z`.
pub(crate) fn string_key(name: &[u16]) -> u64 {
    name.iter().fold(0xcbf2_9ce4_8422_2325_u64, |hash, &unit| {
        let lowered = u8::try_from(unit).map_or(unit, |byte| u16::from(byte.to_ascii_lowercase()));
        hash.wrapping_mul(0x0100_0000_01b3) ^ u64::from(lowered)
    })
}

/// In a localized resource key the type and group are hexadecimal. The instance
/// can also be written as two words with eight digits after the apostrophe.
pub(crate) fn key_instance(key: &str) -> Option<u64> {
    fn hex(word: &str) -> Option<u64> {
        let word = word.trim_ascii_start();
        let word = word
            .strip_prefix("0x")
            .or_else(|| word.strip_prefix("0X"))
            .unwrap_or(word);
        u64::from_str_radix(word, 16).ok()
    }
    let (kind, rest) = key.split_once(':')?;
    let (group, instance) = rest.split_once(':')?;
    hex(kind)?;
    hex(group)?;
    let instance = instance.trim_ascii_start().split(' ').next()?;
    if let Some((high, low)) = instance.split_once('\'') {
        let high = u32::try_from(hex(high)?).ok()?;
        let low = u32::try_from(hex(low)?).ok().filter(|_| low.len() == 8)?;
        return Some(u64::from(high) << 32 | u64::from(low));
    }
    hex(instance)
}

impl LocalizedStrings {
    pub(crate) fn from_vfs(locale: &str, vfs: &oh_vfs::Vfs) -> Self {
        let ordered = vfs.type_by_precedence(oh_formats::types::STBL);
        let own = locale_index(locale);
        let fallback = locale_index(fallback_locale(locale));
        let mut ids = vec![own];
        if fallback != own {
            ids.push(fallback);
        }
        let mut tables = Vec::new();
        for id in ids {
            for entry in ordered
                .iter()
                .filter(|entry| (entry.tgi().instance >> 56) as u8 == id)
            {
                // A table that cannot be read keeps its place and holds nothing.
                let table = vfs
                    .read(entry)
                    .ok()
                    .and_then(|bytes| oh_formats::stbl::parse(&bytes).ok())
                    .unwrap_or_else(|| oh_formats::stbl::parse(&EMPTY_TABLE).expect("empty STBL"));
                tables.push(table);
            }
        }
        Self::new(locale, &tables)
    }
}

const EMPTY_TABLE: [u8; 17] = [
    b'S', b'T', b'B', b'L', 2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
];

pub(crate) fn layout_string(key: u64) -> String {
    active()
        .strings()
        .map_or_else(String::new, |strings| strings.layout_text(key))
}

/// `LocalizedStringService_GetLocalizedStringByUInt64`.
pub(crate) fn localized_string(key: u64) -> *mut std::ffi::c_void {
    let service = active();
    let Some(strings) = service.strings() else {
        crate::saved_native_reader::record_initialization_stub(
            "LocalizedStringService_GetLocalizedStringByUInt64",
        );
        return std::ptr::null_mut();
    };
    managed(&strings.text(key).encode_utf16().collect::<Vec<_>>())
}

/// A malformed UI resource key is distinct from a missing translation.
pub(crate) fn localized_string_by_key(key: Option<Vec<u16>>) -> *mut std::ffi::c_void {
    key.as_deref()
        .and_then(|text| key_instance(&String::from_utf16_lossy(text)))
        .map_or(std::ptr::null_mut(), localized_string)
}

/// `LocalizedStringService_GetLocalizedStringByString` hashes the supplied name
/// before looking up the localized text.
pub(crate) fn localized_string_by_name(name: &[u16]) -> *mut std::ffi::c_void {
    let service = active();
    let Some(strings) = service.strings() else {
        crate::saved_native_reader::record_initialization_stub(
            "LocalizedStringService_GetLocalizedStringByString",
        );
        return std::ptr::null_mut();
    };
    managed(
        &strings
            .text(string_key(name))
            .encode_utf16()
            .collect::<Vec<_>>(),
    )
}

#[cfg(test)]
mod tests {
    use super::{fallback_locale, locale_index, string_key, LocalizedStrings};
    use super::{logo_suffix, service_locale};

    fn table(entries: &[(u64, &str)]) -> oh_formats::stbl::StringTable {
        let mut bytes = vec![b'S', b'T', b'B', b'L', 2, 0, 0];
        bytes.extend_from_slice(&(entries.len() as u32).to_le_bytes());
        bytes.extend_from_slice(&[0; 6]);
        for (key, text) in entries {
            let units: Vec<u16> = text.encode_utf16().collect();
            bytes.extend_from_slice(&key.to_le_bytes());
            bytes.extend_from_slice(&(units.len() as u32).to_le_bytes());
            for unit in units {
                bytes.extend_from_slice(&unit.to_le_bytes());
            }
        }
        oh_formats::stbl::parse(&bytes).unwrap()
    }

    #[test]
    fn the_first_nonempty_string_answers_and_later_tables_spell_the_copyright() {
        let tables = [
            table(&[(1, "один ©"), (2, "")]),
            table(&[(2, "два ©"), (1, "иное"), (3, "три")]),
        ];
        let strings = LocalizedStrings::new("ru-ru", &tables);
        assert_eq!(strings.text(1), "один ©");
        assert_eq!(strings.text(2), "два (C)");
        assert_eq!(strings.text(3), "три");
        assert_eq!(strings.text(4), "");
        let japanese = LocalizedStrings::new("ja-jp", &tables);
        assert_eq!(japanese.text(2), "два ©");
    }

    #[test]
    fn layout_strings_expand_only_the_native_escapes_after_lookup() {
        let tables = [
            table(&[(1, r"A\nB\^C©"), (2, "")]),
            table(&[(1, "ignored"), (2, r"\nD\^©&amp;")]),
        ];
        let strings = LocalizedStrings::new("ru-ru", &tables);
        assert_eq!(strings.layout_text(1), "A\nB\u{a0}C©");
        assert_eq!(strings.layout_text(2), "\nD\u{a0}©&amp;");
        assert_eq!(strings.layout_text(3), "");
        assert_eq!(strings.text(1), r"A\nB\^C©");
        let japanese = LocalizedStrings::new("ja-jp", &tables);
        assert_eq!(japanese.layout_text(1), "A\nB\u{a0}C©");
        assert_eq!(japanese.layout_text(2), "\nD\u{a0}(C)&amp;");
    }

    #[test]
    fn resource_keys_resolve_instances_without_hashing_names() {
        use super::key_instance;
        let expected = Some(0x1234_5678_9abc_def0);
        assert_eq!(key_instance("1:f:123456789abcdef0"), expected);
        assert_eq!(key_instance("0xa:0:12345678'9AbCdef0 note"), expected);
        assert_eq!(key_instance("1:0:123456789'9abcdef0"), None);
        assert_eq!(key_instance("1:0:0'1"), None);
        assert_eq!(key_instance("Ui/Example"), None);
        assert!(super::localized_string_by_key(None).is_null());
        assert!(super::localized_string_by_key(Some(vec![])).is_null());
    }

    #[test]
    fn changing_language_replaces_tables_without_invalidating_existing_readers() {
        use super::{Arc, Service};
        let mut active = Arc::new(Service::new("ru-RU".to_owned()));
        let reader = active.clone();
        let ru = table(&[(1, "Текст")]);
        active
            .strings
            .get_or_init(|| LocalizedStrings::new("ru-ru", [&ru]));
        let request = |name: &str| name.encode_utf16().collect::<Vec<_>>();
        Service::select(&mut active, Some(&request("RU-ru")));
        assert!(Arc::ptr_eq(&active, &reader));
        Service::select(&mut active, Some(&request("de-DE")));
        assert_eq!(active.name(), "de-de");
        assert!(active.strings.get().is_none());
        assert_eq!(reader.strings().unwrap().text(1), "Текст");
        Service::select(&mut active, None);
        assert_eq!(active.name(), "en-us");
    }

    #[test]
    fn locales_take_their_table_index_and_fallback() {
        assert_eq!(locale_index("ru-ru"), 0x12);
        assert_eq!(locale_index("es-mx"), 0x14);
        assert_eq!(locale_index("tr-tr"), 0);
        assert_eq!(fallback_locale("es-mx"), "es-es");
        assert_eq!(fallback_locale("ko-kr"), "en-us");
        assert_eq!(fallback_locale("ru-ru"), "ru-ru");
    }

    #[test]
    fn string_keys_hash_lowered_units_with_fnv1() {
        let units = |text: &str| text.encode_utf16().collect::<Vec<_>>();
        assert_eq!(string_key(&[]), 0xcbf2_9ce4_8422_2325);
        assert_eq!(
            string_key(&units("A")),
            0xcbf2_9ce4_8422_2325_u64.wrapping_mul(0x0100_0000_01b3) ^ 0x61
        );
        assert_eq!(
            string_key(&units("Gameplay/X")),
            string_key(&units("gameplay/x"))
        );
        assert_ne!(string_key(&units("Ж")), string_key(&units("ж")));
    }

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
