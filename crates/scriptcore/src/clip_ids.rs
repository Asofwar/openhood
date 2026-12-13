//! Clip instance identifiers selected by animation age.
//!
//! The rules are described in `docs/scriptcore/Animation.md`.

/// Age letters, their numeric code and the `AnimationAge` hash that selects them.
const AGES: [(&[u8], u64, u32); 16] = [
    (b"a", 0, 0xa413_5ff7),
    (b"b", 1, 0x5bf9_cde9),
    (b"p", 2, 0x9f42_02b7),
    (b"c", 3, 0xfff7_5a95),
    (b"t", 4, 0xc62c_1b35),
    (b"h", 5, 0x9994_b2ae),
    (b"e", 6, 0x3a25_6b2b),
    (b"ad", 8, 0x260a_22b4),
    (b"cd", 9, 0x4356_95e1),
    (b"al", 10, 0x126d_9995),
    (b"ac", 13, 0x2410_db06),
    (b"cc", 14, 0x76ec_bd50),
    (b"ah", 16, 0x17e2_30a1),
    (b"ch", 17, 0x85b7_e893),
    (b"ab", 18, 0x940e_366e),
    (b"ar", 19, 0xcbaf_d7fd),
];

/// Every age prefix is rewritten to the adult letter before hashing.
const NORMALIZED_AGE: &[u8] = b"a";

fn age_code(age: u32) -> u64 {
    AGES.iter()
        .find(|entry| entry.2 == age)
        .map_or(0, |entry| entry.1)
}

fn normalized_part(part: &[u8]) -> &[u8] {
    if AGES.iter().any(|entry| entry.0 == part) {
        NORMALIZED_AGE
    } else {
        part
    }
}

/// Replaces the age letters of a clip prefix such as `c2a_` or `t_`.
///
/// Returns the name unchanged when the prefix does not have the expected shape.
pub(crate) fn normalized_name(name: &[u8]) -> Vec<u8> {
    let Some(end) = name.iter().position(|&byte| byte == b'_') else {
        return name.to_vec();
    };
    let prefix = &name[..end];
    if prefix.len() > 5 {
        return name.to_vec();
    }
    let (actor, target) = match prefix.iter().position(|&byte| byte == b'2') {
        Some(split @ (1 | 2)) => (Some(&prefix[..split]), &prefix[split + 1..]),
        Some(_) => return name.to_vec(),
        None => (None, prefix),
    };
    if !matches!(target.len(), 1 | 2) {
        return name.to_vec();
    }
    let mut result = Vec::with_capacity(name.len());
    if let Some(actor) = actor {
        result.extend_from_slice(normalized_part(actor));
        result.push(b'2');
    }
    result.extend_from_slice(normalized_part(target));
    result.extend_from_slice(&name[end..]);
    result
}

/// 64-bit FNV-1 over lowercase bytes; each byte is sign-extended before the exclusive or.
pub(crate) fn name_hash(name: &[u8]) -> u64 {
    name.iter().fold(0xcbf2_9ce4_8422_2325_u64, |hash, &byte| {
        hash.wrapping_mul(0x0100_0000_01b3) ^ (byte.to_ascii_lowercase() as i8 as i64 as u64)
    })
}

/// Resolves the clip instance for a name and the two requested ages.
///
/// Returns `None` for a name that is not plain ASCII or spells an explicit
/// hexadecimal instance, because neither form is modelled.
pub(crate) fn clip_instance_for_ages(name: &str, actor_age: u32, target_age: u32) -> Option<u64> {
    if !name.is_ascii() || name.contains("_0x") {
        return None;
    }
    let base = name_hash(&normalized_name(name.as_bytes())) & !(1 << 63);
    Some(instance_for_ages(base, actor_age, target_age))
}

/// Apply the age mask to an already normalized clip instance.
pub(crate) fn instance_for_ages(base: u64, actor_age: u32, target_age: u32) -> u64 {
    let ages = (age_code(actor_age) << 56) | (age_code(target_age) << 48);
    let flag = if ages == 0 { 0 } else { 1 << 63 };
    (base ^ ages) | flag
}

/// Resolves a named movement clip using the age codes embedded in its prefix.
#[cfg(any(native_stubs, test))]
pub(crate) fn clip_instance_from_name(name: &str) -> Option<u64> {
    let age = |part: &str| {
        AGES.iter()
            .find(|entry| entry.0 == part.as_bytes())
            .map_or(0, |entry| entry.2)
    };
    let prefix = name
        .split_once('_')
        .filter(|(prefix, _)| prefix.len() <= 5)
        .map_or("", |(prefix, _)| prefix);
    let (actor, target) = prefix.split_once('2').unwrap_or((prefix, ""));
    clip_instance_for_ages(name, age(actor), age(target))
}

/// The name-only call derives both ages from the prefix. The original
/// converts the input into a buffer of 256 bytes including its terminator.
#[cfg(native_stubs)]
pub(crate) fn named_instance(name: Option<std::ffi::OsString>) -> u64 {
    let resolved = name
        .as_deref()
        .and_then(std::ffi::OsStr::to_str)
        .filter(|s| s.len() < 256)
        .and_then(clip_instance_from_name);
    resolved.unwrap_or_else(|| {
        crate::saved_native_reader::record_unimplemented("Animation_GetClipInstanceId");
        0
    })
}

/// Resource availability is independent of an object's current animation tracks.
#[cfg(native_stubs)]
pub(crate) fn clip_exists(instance: u64, group: u32) -> u8 {
    u8::from(crate::resources::resource_exists_by_key(&oh_dbpf::Tgi {
        type_id: oh_formats::types::CLIP,
        group,
        instance,
    }))
}

/// Native entry for `Animation_GetClipInstanceIdForAges`.
#[cfg(native_stubs)]
pub(crate) fn clip_instance_id(name: Option<std::ffi::OsString>, actor: u32, target: u32) -> u64 {
    let resolved = name
        .as_deref()
        .and_then(std::ffi::OsStr::to_str)
        .and_then(|name| clip_instance_for_ages(name, actor, target));
    resolved.unwrap_or_else(|| {
        crate::saved_native_reader::record_unimplemented("Animation_GetClipInstanceIdForAges");
        0
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rewrites_one_and_two_letter_age_prefixes() {
        assert_eq!(normalized_name(b"c2a_sit_x"), b"a2a_sit_x");
        assert_eq!(normalized_name(b"ad2cc_sniff"), b"a2a_sniff");
        assert_eq!(normalized_name(b"t_idle"), b"a_idle");
        assert_eq!(normalized_name(b"a2o_pool"), b"a2o_pool");
        assert_eq!(normalized_name(b"zz_idle"), b"zz_idle");
    }

    #[test]
    fn leaves_names_without_an_age_prefix_unchanged() {
        for name in [
            &b"idle"[..],
            b"abcdef_x",
            b"abc2d_x",
            b"a2_x",
            b"a2bcd_x",
            b"2a_x",
        ] {
            assert_eq!(normalized_name(name), name);
        }
    }

    #[test]
    fn hashes_the_normalized_name_and_marks_selected_ages() {
        let base = name_hash(b"a2a_sit_x") & !(1 << 63);
        assert_eq!(clip_instance_for_ages("c2a_sit_x", 0, 0), Some(base));
        // Age letters match case-sensitively; the hash then lowercases the unchanged prefix.
        let unnormalized = name_hash(b"c2a_sit_x") & !(1 << 63);
        assert_eq!(
            clip_instance_for_ages("C2A_SIT_X", 0, 0),
            Some(unnormalized)
        );
        let adult = 0xa413_5ff7;
        assert_eq!(
            clip_instance_for_ages("c2a_sit_x", adult, adult),
            Some(base)
        );
        let (teen, elder) = (0xc62c_1b35, 0x3a25_6b2b);
        assert_eq!(
            clip_instance_for_ages("c2a_sit_x", teen, elder),
            Some((base ^ (4 << 56) ^ (6 << 48)) | (1 << 63))
        );
        assert_eq!(
            clip_instance_for_ages("c2a_sit_x", 0xdead_beef, 0),
            Some(base)
        );
    }

    #[test]
    fn declines_explicit_hex_and_non_ascii_names() {
        assert_eq!(clip_instance_for_ages("a_0x1234", 0, 0), None);
        assert_eq!(clip_instance_for_ages("a_é", 0, 0), None);
    }

    #[test]
    fn motion_names_take_ages_from_the_prefix_itself() {
        let base = name_hash(b"a2o_trace") & !(1 << 63);
        assert_eq!(clip_instance_from_name("a2o_trace"), Some(base));
        assert_eq!(
            clip_instance_from_name("c2o_trace"),
            Some((base ^ (3 << 56)) | (1 << 63))
        );
        let base = name_hash(b"a2a_trace") & !(1 << 63);
        assert_eq!(
            clip_instance_from_name("ad2e_trace"),
            Some((base ^ (8 << 56) ^ (6 << 48)) | (1 << 63))
        );
        let base = name_hash(b"a_trace") & !(1 << 63);
        assert_eq!(
            clip_instance_from_name("p_trace"),
            Some((base ^ (2 << 56)) | (1 << 63))
        );
        assert_eq!(
            clip_instance_from_name("P_trace"),
            Some(name_hash(b"P_trace") & !(1 << 63))
        );
        assert_eq!(clip_instance_from_name("x_0x12"), None);
        assert_eq!(clip_instance_from_name("é"), None);
    }

    #[test]
    fn hashes_with_the_documented_fnv_constants() {
        assert_eq!(name_hash(b""), 0xcbf2_9ce4_8422_2325);
        assert_eq!(
            name_hash(b"a"),
            0xcbf2_9ce4_8422_2325_u64.wrapping_mul(0x0100_0000_01b3) ^ 0x61
        );
    }
}
