//! `ScriptCore.EAText`: money, number and time strings of the game locale,
//! formatted by TS3W's locale formatter (`0x4463F0`..`0x44AF20`).

/// Locale formats of the countries TS3W registers for the string service
/// locales (`0x1152D30`, records split at `^`): the AM and PM words, the
/// time pattern, the group and decimal separators and the positive and
/// negative money patterns.
struct Country {
    locale: &'static str,
    meridiem: &'static str,
    time: &'static str,
    group: &'static str,
    decimal: &'static str,
    positive: &'static str,
    negative: &'static str,
}

#[rustfmt::skip]
const COUNTRIES: [Country; 23] = [
    Country { locale: "en-us", meridiem: "AM,PM", time: "%h:%<02M:%<02S %<A", group: ",", decimal: ".", positive: "%$%W%?p%?02F", negative: "-%$%W%?p%?02F" },
    Country { locale: "zh-cn", meridiem: "\u{4e0a}\u{5348},\u{4e0b}\u{5348}", time: "%#H:%<#02M:%<#02S", group: ",", decimal: ".", positive: "%$%W%?p%?02F", negative: "%$-%W%?p%?02F" },
    Country { locale: "zh-tw", meridiem: "\u{4e0a}\u{5348},\u{4e0b}\u{5348}", time: "%A\u{a0}%<02h:%<02M:%<02S", group: ",", decimal: ".", positive: "%$%W%?p%?02F", negative: "-%$%W%?p%?02F" },
    Country { locale: "cs-cz", meridiem: "", time: "%#H:%<#02M:%<#02S", group: "\u{a0}", decimal: ",", positive: "%W%?p%?02F\u{a0}%$", negative: "-%W%?p%?02F\u{a0}%$" },
    Country { locale: "da-dk", meridiem: "", time: "%#02H.%<#02M.%<#02S", group: "\u{a0}", decimal: ",", positive: "%W%?p%?02F\u{a0}%$", negative: "-%W%?p%?02F\u{a0}%$" },
    Country { locale: "nl-nl", meridiem: "", time: "%H:%<02M:%<02S", group: ".", decimal: ",", positive: "%$\u{a0}%W%?p%?02F", negative: "%$\u{a0}%W%?p%?02F-" },
    Country { locale: "fi-fi", meridiem: "AM,PM", time: "%#H.%>#02M.%<02S %<A", group: "\u{a0}", decimal: ",", positive: "%W%?p%?02F\u{a0}%$", negative: "-%W%?p%?02F\u{a0}%$" },
    Country { locale: "fr-fr", meridiem: "", time: "%#02H:%<#02M:%<#02S", group: "\u{a0}", decimal: ",", positive: "%W%?p%?02F\u{a0}%$", negative: "-%W%?p%?02F\u{a0}%$" },
    Country { locale: "de-de", meridiem: "AM,PM", time: "%02H:%02M:%<02S %<A", group: ".", decimal: ",", positive: "%W%?p%?02F\u{a0}%$", negative: "-%W%?p%?02F\u{a0}%$" },
    Country { locale: "el-gr", meridiem: "\u{3c0}\u{3bc},\u{3bc}\u{3bc}", time: "%h:%<02M:%<02S %<A", group: ".", decimal: ",", positive: "%W%?p%?02F\u{a0}%$", negative: "-%W%?p%?02F\u{a0}%$" },
    Country { locale: "hu-hu", meridiem: "de.,du.", time: "%>A %02H:%<02M:%<02S", group: "", decimal: ",", positive: "%W%?p%?02F\u{a0}%$", negative: "-%W%?p%?02F\u{a0}%$" },
    Country { locale: "it-it", meridiem: "", time: "%0H:%<02M:%<02S", group: ".", decimal: ",", positive: "%$%W%?p%?02F", negative: "-%$%W%?p%?02F" },
    Country { locale: "ja-jp", meridiem: "", time: "%H:%<02M:%<02S", group: ",", decimal: ".", positive: "%$%W%?p%?02F", negative: "-%$%W%?p%?02F" },
    Country { locale: "ko-kr", meridiem: "AM,PM", time: "%h:%<02M:%<02S %<A", group: ",", decimal: ".", positive: "%$%W%?p%?02F", negative: "-%$%W%?p%?02F" },
    Country { locale: "no-no", meridiem: "", time: "%02h.%<02M.%<02S", group: "\u{a0}", decimal: ",", positive: "%W%?p%?02F\u{a0}%$", negative: "-%W%?p%?02F\u{a0}%$" },
    Country { locale: "pl-pl", meridiem: "", time: "%02H:%<02M:%<02S", group: "", decimal: ",", positive: "%W%?p%?02F\u{a0}%$", negative: "-%W%?p%?02F\u{a0}%$" },
    Country { locale: "pt-pt", meridiem: "AM,PM", time: "%H:%<02M:%<02S %<A", group: ".", decimal: ",", positive: "%W%?p%?02F\u{a0}%$", negative: "-%W%?p%?02F\u{a0}%$" },
    Country { locale: "pt-br", meridiem: "AM,PM", time: "%02H:%<02M:%<02S %<A", group: ".", decimal: ",", positive: "%$\u{a0}%W%?p%?02F", negative: "-%$\u{a0}%W%?p%?02F" },
    Country { locale: "ru-ru", meridiem: "AM,PM", time: "%H:%<02M:%<02S %<A", group: "\u{a0}", decimal: ",", positive: "%W%?p%?02F\u{a0}%$", negative: "-%W%?p%?02F\u{a0}%$" },
    Country { locale: "es-es", meridiem: "AM,PM", time: "%H:%<02M:%<02S %<A", group: ".", decimal: ",", positive: "%W%?p%?02F\u{a0}%$", negative: "-%W%?p%?02F\u{a0}%$" },
    Country { locale: "es-mx", meridiem: "AM,PM", time: "%02H:%<02M:%<02S %<A", group: ",", decimal: ".", positive: "%$%W%?p%?02F", negative: "-%$%W%?p%?02F" },
    Country { locale: "sv-se", meridiem: "", time: "%02H:%<02M:%<02S", group: "\u{a0}", decimal: ",", positive: "%W%?p%?02F\u{a0}%$", negative: "-%W%?p%?02F\u{a0}%$" },
    Country { locale: "th-th", meridiem: "", time: "%H:%<02M:%<02S", group: ",", decimal: ".", positive: "%$%W%?p%?02F", negative: "-%$%W%?p%?02F" },
];

/// The country of a string service locale; an unlisted one uses `en-us`.
fn country(locale: &str) -> &'static Country {
    COUNTRIES
        .iter()
        .find(|country| country.locale == locale)
        .unwrap_or(&COUNTRIES[0])
}

#[cfg(native_stubs)]
fn current_country() -> &'static Country {
    let locale = crate::game_locale::service_locale(&crate::game_locale::configured());
    country(&String::from_utf16_lossy(&locale))
}

/// The money symbol `EAText_GetMoneyString` (`0x7419B0`) passes: `§`.
const SIMOLEON: &str = "\u{a7}";
/// The modifiers `EAText_GetMoneyString` passes: no fraction, no point.
const MONEY_MODIFIERS: &str = "%-F%-p";
/// The fixed number pattern of `0x449110`.
const NUMBER_PATTERN: &str = "%N%?p%?2F";
/// The output buffer of the natives holds 0x40 units with the terminator.
const OUTPUT_LIMIT: usize = 0x3f;

const OPTIONAL: u32 = 0x01;
const ZERO_PAD: u32 = 0x02;
const OWNS_AFTER: u32 = 0x08;
const OWNS_BEFORE: u32 = 0x10;
const SUPPRESSED: u32 = 0x20;
const ALTERNATE: u32 = 0x40;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Kind {
    Number,
    Whole,
    Fraction,
    Hour12,
    Hour24,
    Minute,
    Second,
    Meridiem,
    Day,
    Month,
    Year,
    Currency,
    Point,
    Percent,
}

/// One `%` field (`0x4463F0`, stride `0x4C`): flags, kind, width,
/// precision, the positions of `%` and of the kind letter, and its text.
#[derive(Clone, Debug)]
struct Token {
    flags: u32,
    kind: Kind,
    width: i32,
    precision: i32,
    start: usize,
    end: usize,
    text: Vec<u16>,
}

fn units(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}

/// `0x4463F0`: at most `limit` fields; `None` when a field has no kind or
/// when the limit stopped the search before the end of the pattern (the
/// callers then fail). Text after the last field is otherwise literal.
fn parse(pattern: &[u16], limit: usize) -> Option<Vec<Token>> {
    let mut tokens = Vec::new();
    let mut from = 0;
    while tokens.len() < limit {
        let Some(start) = pattern[from..]
            .iter()
            .position(|&unit| unit == u16::from(b'%'))
            .map(|offset| from + offset)
        else {
            break;
        };
        let (mut flags, mut width, mut precision) = (0, -1, -1);
        let (mut width_seen, mut precision_seen, mut point) = (false, false, false);
        let mut at = start + 1;
        let kind = loop {
            let unit = *pattern.get(at)?;
            let Some(letter) = char::from_u32(u32::from(unit)) else {
                at += 1;
                continue;
            };
            match letter {
                '%' if pattern.get(at + 1) == Some(&u16::from(b'%')) => break Kind::Percent,
                '#' => flags |= ALTERNATE,
                '+' => flags |= 0x04,
                '-' => flags |= SUPPRESSED,
                '@' => flags |= 0x80,
                '?' => flags |= OPTIONAL,
                '<' => flags |= OWNS_BEFORE,
                '>' => flags |= OWNS_AFTER,
                '.' => {
                    point = true;
                    width_seen = true;
                }
                '0' if point => precision = 0,
                '0' => flags |= ZERO_PAD,
                '1'..='9' => {
                    let digit = letter as i32 - '0' as i32;
                    if !width_seen {
                        width_seen = true;
                        width = digit;
                    } else if !precision_seen {
                        precision_seen = true;
                        precision = digit;
                    }
                }
                'N' => break Kind::Number,
                'W' => break Kind::Whole,
                'F' => break Kind::Fraction,
                'h' => break Kind::Hour12,
                'H' => break Kind::Hour24,
                'M' => break Kind::Minute,
                'S' => break Kind::Second,
                'A' => break Kind::Meridiem,
                'd' => break Kind::Day,
                'm' => break Kind::Month,
                'y' => break Kind::Year,
                '$' => break Kind::Currency,
                'p' => break Kind::Point,
                _ => {}
            }
            at += 1;
        };
        tokens.push(Token {
            flags,
            kind,
            width,
            precision,
            start,
            end: at,
            text: Vec::new(),
        });
        from = at + 1;
    }
    let cut = tokens.len() == limit
        && tokens
            .last()
            .is_some_and(|last| last.end + 1 < pattern.len());
    (!cut).then_some(tokens)
}

/// `0x4476B0`: each modifier field sets width, precision and flags of the
/// pattern fields of its kind, keeping their `<`, `>` and `-`.
fn modify(tokens: &mut [Token], modifiers: &str) -> Option<()> {
    for modifier in parse(&units(modifiers), 16)? {
        for token in tokens
            .iter_mut()
            .filter(|token| token.kind == modifier.kind)
        {
            token.width = modifier.width;
            token.precision = modifier.precision;
            token.flags = (token.flags & 0x38) | modifier.flags;
        }
    }
    Some(())
}

/// `0x4477F0`: digits in groups of three with the group separator, padded
/// or cut to the width; `sign` keeps a leading minus.
fn grouped(token: &Token, sign: bool, group: &[u16], out: &mut Vec<u16>) {
    let mut digits = token.text.as_slice();
    if digits.first() == Some(&u16::from(b'-')) {
        if sign {
            out.push(u16::from(b'-'));
        }
        digits = &digits[1..];
    }
    let mut length = digits.len();
    let (mut leading, mut trailing, mut zeros) = (0, 0, 0);
    if let Ok(width) = usize::try_from(token.width) {
        if length < width {
            if token.flags & ZERO_PAD != 0 {
                zeros = width - length;
            }
        } else {
            length = width;
        }
        if token.kind == Kind::Fraction {
            trailing = zeros;
        } else {
            leading = zeros;
        }
    }
    let total = zeros + length;
    let mut groups = total.div_ceil(3).max(1);
    let mut phase = (3 - total % 3) % 3;
    let mut next = digits[..length].iter();
    for _ in 0..groups + zeros + length - 1 {
        if phase < 3 {
            phase += 1;
            if leading > 0 {
                leading -= 1;
                out.push(u16::from(b'0'));
            } else if let Some(&digit) = next.next() {
                out.push(digit);
            } else if trailing > 0 {
                trailing -= 1;
                out.push(u16::from(b'0'));
            }
        } else if groups > 0 {
            groups -= 1;
            out.extend_from_slice(group);
            phase = 0;
        }
    }
}

/// `0x448590`: the text, zero padded to the width with `0`, else cut to it.
fn padded(token: &Token, out: &mut Vec<u16>) {
    let Ok(width) = usize::try_from(token.width) else {
        out.extend_from_slice(&token.text);
        return;
    };
    let mut text = token.text.as_slice();
    if text.first() == Some(&u16::from(b'-')) {
        out.push(u16::from(b'-'));
        text = &text[1..];
    }
    if width > text.len() && token.flags & ZERO_PAD != 0 {
        out.extend(std::iter::repeat(u16::from(b'0')).take(width - text.len()));
        out.extend_from_slice(text);
    } else {
        out.extend_from_slice(&text[..width.min(text.len())]);
    }
}

/// `0x448E50` with `0x448640` per field: literal text between fields, the
/// fields, then the text after the last one. A suppressed field drops the
/// text before it when it has `<` and the text after it when it has `>`.
fn compose(pattern: &[u16], tokens: &[Token], country: &Country) -> Vec<u16> {
    let (group, decimal) = (units(country.group), units(country.decimal));
    let mut out = Vec::new();
    let mut cursor = 0;
    for (index, token) in tokens.iter().enumerate() {
        let next = tokens.get(index + 1);
        if token.flags & SUPPRESSED != 0 {
            if cursor < token.start {
                if token.flags & OWNS_BEFORE == 0 {
                    out.extend_from_slice(&pattern[cursor..token.start]);
                }
                cursor = token.end + 1;
            }
            let limit = next.map_or(pattern.len(), |next| next.start);
            if cursor < pattern.len() && cursor < limit {
                cursor = if token.flags & OWNS_AFTER == 0 {
                    token.end + 1
                } else {
                    next.map_or(pattern.len(), |next| next.end + 1)
                };
            }
            continue;
        }
        if cursor < token.start {
            out.extend_from_slice(&pattern[cursor..token.start]);
            cursor = token.end + 1;
        }
        match token.kind {
            Kind::Number => grouped(token, true, &group, &mut out),
            Kind::Whole | Kind::Fraction => grouped(token, false, &group, &mut out),
            Kind::Hour12 | Kind::Hour24 | Kind::Minute | Kind::Second | Kind::Year => {
                padded(token, &mut out)
            }
            Kind::Day | Kind::Month if token.flags & ALTERNATE != 0 => padded(token, &mut out),
            Kind::Point => out.extend_from_slice(&decimal),
            Kind::Meridiem | Kind::Day | Kind::Month | Kind::Currency | Kind::Percent => {
                out.extend_from_slice(&token.text)
            }
        }
        if cursor < token.end {
            cursor = token.end + 1;
        }
    }
    out.extend_from_slice(&pattern[cursor.min(pattern.len())..]);
    out.truncate(OUTPUT_LIMIT);
    out
}

/// `0x4FF040`: a sign, the integer digits and, when it is not zero, a point
/// and the fraction to eight places without trailing zeros. Split as
/// `0x4495B0` does: the integer part keeps the sign.
fn split(value: f64) -> (Vec<u16>, Vec<u16>) {
    let text = format!("{:.8}", value.abs());
    let (whole, fraction) = text.split_once('.').unwrap_or((&text, ""));
    let mut whole = units(whole);
    if value < 0.0 {
        whole.insert(0, u16::from(b'-'));
    }
    (whole, units(fraction.trim_end_matches('0')))
}

/// `0x4495B0` → `0x449370` for the money natives.
fn money(country: &Country, amount: i64) -> Vec<u16> {
    let (whole, fraction) = split(amount as f64);
    let pattern = units(if whole.first() == Some(&u16::from(b'-')) {
        country.negative
    } else {
        country.positive
    });
    let Some(mut tokens) = parse(&pattern, 8) else {
        return Vec::new();
    };
    if modify(&mut tokens, MONEY_MODIFIERS).is_none() {
        return Vec::new();
    }
    for token in &mut tokens {
        match token.kind {
            Kind::Number | Kind::Whole => token.text.clone_from(&whole),
            Kind::Fraction => token.text.clone_from(&fraction),
            Kind::Currency => token.text = units(SIMOLEON),
            _ => {}
        }
    }
    compose(&pattern, &tokens, country)
}

/// `0x449110`: the fraction and its point disappear when the fraction is
/// empty.
fn number(country: &Country, value: f64) -> Vec<u16> {
    let (whole, fraction) = split(value);
    let pattern = units(NUMBER_PATTERN);
    let Some(mut tokens) = parse(&pattern, 8) else {
        return Vec::new();
    };
    let (mut point, mut fraction_shown) = (None, true);
    for (index, token) in tokens.iter_mut().enumerate() {
        match token.kind {
            Kind::Number | Kind::Whole => token.text.clone_from(&whole),
            Kind::Fraction => {
                token.text.clone_from(&fraction);
                if token.flags & OPTIONAL != 0 && fraction.is_empty() {
                    token.flags |= SUPPRESSED;
                    fraction_shown = false;
                }
            }
            Kind::Point => point = Some(index),
            _ => {}
        }
    }
    if let Some(index) = point.filter(|&index| index > 0) {
        if !fraction_shown && tokens[index].flags & OPTIONAL != 0 {
            tokens[index].flags |= SUPPRESSED;
        }
    }
    compose(&pattern, &tokens, country)
}

/// `0x44AF20` with the hour mode `EAText_GetTimeString` (`0x741B80`) passes:
/// 12 or 24.
fn time(country: &Country, hour: i32, minute: i32, second: i32, twelve: bool) -> Vec<u16> {
    let mode = if twelve { 12 } else { 24 };
    let pattern = units(country.time);
    let Some(mut tokens) = parse(&pattern, 16) else {
        return Vec::new();
    };
    let mut hour = if hour == 24 { 0 } else { hour };
    let (mut am, mut pm) = (false, false);
    let (mut minute_at, mut second_at, mut meridiem_at) = (None, None, None);
    for (index, token) in tokens.iter_mut().enumerate() {
        match token.kind {
            Kind::Hour12 | Kind::Hour24 => {
                if (token.kind == Kind::Hour12 && mode != 24)
                    || (token.kind == Kind::Hour24 && mode == 12)
                {
                    if hour >= 12 {
                        if hour > 12 {
                            hour -= 12;
                        }
                        pm = true;
                    } else {
                        if hour == 0 {
                            hour = 12;
                        }
                        am = true;
                    }
                }
                token.text = units(&hour.to_string());
            }
            Kind::Minute => {
                token.text = units(&minute.to_string());
                minute_at = Some(index);
            }
            Kind::Second => {
                token.text = units(&second.to_string());
                second_at = Some(index);
            }
            Kind::Meridiem => meridiem_at = Some(index),
            _ => {}
        }
    }
    let seconds_hidden = match second_at {
        Some(index) => {
            let hidden =
                second < 0 || minute < 0 || (second == 0 && tokens[index].flags & OPTIONAL != 0);
            if hidden {
                tokens[index].flags |= SUPPRESSED;
            }
            hidden
        }
        None => minute_at.is_some(),
    };
    if let Some(index) = minute_at {
        if minute < 0 || (seconds_hidden && minute == 0 && tokens[index].flags & OPTIONAL != 0) {
            tokens[index].flags |= SUPPRESSED;
        }
    }
    if let Some(index) = meridiem_at {
        if !am && !pm {
            tokens[index].flags |= SUPPRESSED;
        } else {
            // `0x44A0F0` with 0x1A (AM) or 0x1B (PM): the item of the
            // comma separated words (`0x446340`).
            let item = usize::from(pm);
            tokens[index].text = country
                .meridiem
                .split(',')
                .nth(item)
                .map(units)
                .unwrap_or_default();
        }
    }
    compose(&pattern, &tokens, country)
}

#[cfg(native_stubs)]
fn managed(text: &[u16]) -> *mut std::ffi::c_void {
    crate::resources::task_string(text, 0u16).map_or(std::ptr::null_mut(), |value| value.cast())
}

/// `EAText_GetMoneyString` (`0x7419B0`).
#[cfg(native_stubs)]
pub(crate) fn money_string(amount: i64) -> *mut std::ffi::c_void {
    managed(&money(current_country(), amount))
}

/// `EAText_GetNumberString` (`0x741AA0`).
#[cfg(native_stubs)]
pub(crate) fn number_string(value: f64) -> *mut std::ffi::c_void {
    managed(&number(current_country(), value))
}

/// `EAText_GetTimeString` (`0x741B80`).
#[cfg(native_stubs)]
pub(crate) fn time_string(
    hour: i32,
    minute: i32,
    second: i32,
    twelve: bool,
) -> *mut std::ffi::c_void {
    managed(&time(current_country(), hour, minute, second, twelve))
}

/// The collator's locale table (`0x1147D60`, 43 entries): a locale name and,
/// after its terminator, the language identifier in hexadecimal. The first
/// entry maps `en-us` to the user's default locale.
const COLLATION_LOCALES: [(&str, u32); 43] = [
    ("en-us", 0x0400),
    ("sq-al", 0x041c),
    ("ar-sa", 0x0401),
    ("zh-tw", 0x0404),
    ("zh-cn", 0x0804),
    ("zh-hk", 0x0c04),
    ("zh-sg", 0x1004),
    ("cs-cz", 0x0405),
    ("da-dk", 0x0406),
    ("nl-nl", 0x0413),
    ("nl-be", 0x0813),
    ("en-us", 0x0409),
    ("en-gb", 0x0809),
    ("fi-fi", 0x040b),
    ("fr-fr", 0x040c),
    ("fr-be", 0x080c),
    ("fr-ca", 0x0c0c),
    ("de-de", 0x0407),
    ("de-ch", 0x0807),
    ("el-gr", 0x0408),
    ("iw-il", 0x040d),
    ("hi-in", 0x0439),
    ("hu-hu", 0x040e),
    ("is-is", 0x040f),
    ("it-it", 0x0410),
    ("it-ch", 0x0810),
    ("ja-jp", 0x0411),
    ("ko-kp", 0x0412),
    ("ko-kr", 0x0412),
    ("no-no", 0x0414),
    ("pl-pl", 0x0415),
    ("pt-br", 0x0416),
    ("pt-pt", 0x0816),
    ("ro-ro", 0x0418),
    ("ru-ru", 0x0419),
    ("sk-sk", 0x041b),
    ("es-es", 0x0c0a),
    ("es-mx", 0x080a),
    ("es-es", 0x040a),
    ("sv-se", 0x041d),
    ("sv-fi", 0x081d),
    ("th-th", 0x041e),
    ("tr-tr", 0x041f),
];

/// `LOCALE_USER_DEFAULT`, which the collator keeps when no entry matches.
const DEFAULT_COLLATION_LOCALE: u32 = 0x0400;

/// `0x470B10`: ASCII letters compared without case, at most `limit`
/// characters, stopping after a common terminator.
fn same_ignoring_case(left: &[u8], right: &[u8], limit: usize) -> bool {
    let at = |text: &[u8], index: usize| text.get(index).copied().unwrap_or(0);
    for index in 0..limit {
        let (a, b) = (at(left, index), at(right, index));
        if !a.eq_ignore_ascii_case(&b) {
            return false;
        }
        if a == 0 {
            return true;
        }
    }
    true
}

/// The collator (`0x452F40`) takes the language of its name: the first entry
/// equal to the name without case (`0x470A60`), otherwise the first entry
/// whose first two characters match (`0x470B10`), otherwise the user's
/// default locale. The name is the string service locale in UTF-8, or
/// `en-us` (`0x1000EB8`) without the service (`0x7418E0`).
fn collation_locale(name: &[u8]) -> u32 {
    COLLATION_LOCALES
        .iter()
        .find(|(locale, _)| same_ignoring_case(name, locale.as_bytes(), usize::MAX))
        .or_else(|| {
            COLLATION_LOCALES
                .iter()
                .find(|(locale, _)| same_ignoring_case(name, locale.as_bytes(), 2))
        })
        .map_or(DEFAULT_COLLATION_LOCALE, |&(_, language)| language)
}

#[cfg(native_stubs)]
#[link(name = "kernel32")]
extern "system" {
    fn CompareStringW(
        locale: u32,
        flags: u32,
        left: *const u16,
        left_length: i32,
        right: *const u16,
        right_length: i32,
    ) -> i32;
}

/// `EAText_Compare` (`0x741820` -> `0x452FE0`): `CompareStringW` with the
/// collator's language, no flags and both lengths counted to the
/// terminator, minus 2. A null string compares as an empty one.
///
/// # Safety
///
/// A non-null pointer must reference a NUL-terminated UTF-16 string.
#[cfg(native_stubs)]
#[allow(unsafe_code)]
pub(crate) unsafe fn compare(left: *const u16, right: *const u16) -> i32 {
    static LOCALE: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
    let locale = *LOCALE.get_or_init(|| {
        let name = crate::game_locale::service_locale(&crate::game_locale::configured());
        // `0x4F38C0` converts the service's locale to UTF-8.
        collation_locale(String::from_utf16_lossy(&name).as_bytes())
    });
    let length = |text: *const u16| {
        if text.is_null() {
            return 0;
        }
        let mut count = 0usize;
        while unsafe { text.add(count).read() } != 0 {
            count += 1;
        }
        i32::try_from(count).unwrap_or(i32::MAX)
    };
    let empty = [0u16];
    let pick = |text: *const u16| if text.is_null() { empty.as_ptr() } else { text };
    let (left_length, right_length) = (length(left), length(right));
    unsafe {
        CompareStringW(
            locale,
            0,
            pick(left),
            left_length,
            pick(right),
            right_length,
        ) - 2
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(units: Vec<u16>) -> String {
        String::from_utf16(&units).unwrap()
    }

    #[test]
    fn money_groups_whole_simoleons_with_the_locale_pattern() {
        let us = country("en-us");
        assert_eq!(text(money(us, 0)), "\u{a7}0");
        assert_eq!(text(money(us, 999)), "\u{a7}999");
        assert_eq!(text(money(us, 1234)), "\u{a7}1,234");
        assert_eq!(text(money(us, 1_234_567)), "\u{a7}1,234,567");
        assert_eq!(text(money(us, -20_500)), "-\u{a7}20,500");
        let ru = country("ru-ru");
        assert_eq!(text(money(ru, 1234)), "1\u{a0}234\u{a0}\u{a7}");
        assert_eq!(text(money(ru, -5)), "-5\u{a0}\u{a7}");
        assert_eq!(text(money(country("zh-cn"), -7)), "\u{a7}-7");
        assert_eq!(text(money(country("pl-pl"), 12_345)), "12345\u{a0}\u{a7}");
    }

    #[test]
    fn text_after_the_last_field_is_kept() {
        let nl = country("nl-nl");
        assert_eq!(text(money(nl, 1000)), "\u{a7}\u{a0}1.000");
        assert_eq!(text(money(nl, -1000)), "\u{a7}\u{a0}1.000-");
    }

    #[test]
    fn a_pattern_cut_by_the_field_limit_fails() {
        assert!(parse(&units("%h%h x"), 2).is_none());
        assert_eq!(parse(&units("%h%h"), 2).unwrap().len(), 2);
        assert_eq!(parse(&units("%h x"), 2).unwrap().len(), 1);
    }

    #[test]
    fn an_unlisted_locale_formats_as_en_us() {
        assert_eq!(country("en-gb").locale, "en-us");
    }

    #[test]
    fn numbers_keep_two_fraction_digits_and_drop_an_empty_fraction() {
        let us = country("en-us");
        assert_eq!(text(number(us, 1234.0)), "1,234");
        assert_eq!(text(number(us, 1234.5)), "1,234.5");
        assert_eq!(text(number(us, 0.125)), "0.12");
        assert_eq!(text(number(us, -1500.25)), "-1,500.25");
        assert_eq!(text(number(country("de-de"), 1500.25)), "1.500,25");
    }

    #[test]
    fn time_follows_the_requested_hour_mode_and_hides_missing_seconds() {
        let us = country("en-us");
        assert_eq!(text(time(us, 21, 5, -1, true)), "9:05 PM");
        assert_eq!(text(time(us, 0, 0, -1, true)), "12:00 AM");
        assert_eq!(text(time(us, 12, 30, -1, true)), "12:30 PM");
        assert_eq!(text(time(us, 21, 5, -1, false)), "21:05");
        assert_eq!(text(time(us, 24, 5, 7, false)), "0:05:07");
        let ru = country("ru-ru");
        assert_eq!(text(time(ru, 21, 5, -1, false)), "21:05");
        assert_eq!(text(time(ru, 21, 5, -1, true)), "9:05 PM");
        assert_eq!(text(time(country("hu-hu"), 9, 5, -1, true)), "de. 09:05");
        assert_eq!(
            text(time(country("zh-tw"), 13, 5, -1, true)),
            "\u{4e0b}\u{5348}\u{a0}01:05"
        );
    }

    #[test]
    fn fields_parse_flags_width_and_precision() {
        let tokens = parse(&units("x%<#02.3M"), 16).unwrap();
        assert_eq!(tokens.len(), 1);
        let token = &tokens[0];
        assert_eq!(token.kind, Kind::Minute);
        assert_eq!(token.flags, OWNS_BEFORE | ALTERNATE | ZERO_PAD);
        assert_eq!((token.width, token.precision), (2, 3));
        assert_eq!((token.start, token.end), (1, 8));
        assert!(parse(&units("%02"), 16).is_none());
    }

    #[test]
    fn the_collator_takes_the_exact_then_the_language_entry() {
        assert_eq!(collation_locale(b"en-us"), 0x0400);
        assert_eq!(collation_locale(b"EN-US"), 0x0400);
        assert_eq!(collation_locale(b"ru-ru"), 0x0419);
        assert_eq!(collation_locale(b"es-es"), 0x0c0a);
        assert_eq!(collation_locale(b"en-au"), 0x0400);
        assert_eq!(collation_locale(b"de-at"), 0x0407);
        assert_eq!(collation_locale(b"pt-xx"), 0x0416);
        assert_eq!(collation_locale(b"xx-yy"), 0x0400);
        assert_eq!(collation_locale(b""), 0x0400);
        assert_eq!(collation_locale(b"e"), 0x0400);
    }

    #[cfg(native_stubs)]
    #[test]
    #[allow(unsafe_code)]
    fn compare_answers_the_collation_order_minus_two() {
        let wide = |text: &str| text.encode_utf16().chain([0]).collect::<Vec<u16>>();
        let (a, b, upper) = (wide("apple"), wide("banana"), wide("Apple"));
        unsafe {
            assert_eq!(compare(a.as_ptr(), b.as_ptr()), -1);
            assert_eq!(compare(b.as_ptr(), a.as_ptr()), 1);
            assert_eq!(compare(a.as_ptr(), a.as_ptr()), 0);
            assert_eq!(compare(a.as_ptr(), upper.as_ptr()), -1);
            assert_eq!(compare(std::ptr::null(), wide("").as_ptr()), 0);
        }
    }
}
