//! Material XML shared by text CASP designs and compiled SIMO presets.

use std::collections::BTreeMap;
use std::fmt::{self, Write};

use oh_dbpf::Tgi;
use quick_xml::escape::escape;
use quick_xml::events::{BytesStart, Event};
use quick_xml::{Reader, XmlVersion};

use super::{Node, Property};

mod inline;
mod tattoo;
pub use inline::encode_inline_design;
pub use tattoo::TattooPreset;

const FNV_PRIME: u32 = 0x0100_0193;
const NULL_KEY: Tgi = Tgi {
    type_id: 0,
    group: 0,
    instance: 0,
};

/// Convert a UTF-16LE design preset into the material XML returned to scripts.
/// If parsing fails, preserve the source code units up to the first terminator.
pub fn material_xml(xml_utf16le: &[u8]) -> Vec<u16> {
    let original: Vec<_> = xml_utf16le
        .chunks_exact(2)
        .map(|bytes| u16::from_le_bytes([bytes[0], bytes[1]]))
        .take_while(|&unit| unit != 0)
        .collect();
    let Some(material) = String::from_utf16(&original)
        .ok()
        .and_then(|xml| read(&xml))
    else {
        return original;
    };
    serialize(material)
}

/// Compare the typed value IDs at each level in native set order.
/// Template names, resource keys and pattern variables are not values.
pub fn design_presets_equal(left: Option<&[u16]>, right: Option<&[u16]>) -> bool {
    fn same(a: &Material, b: &Material) -> bool {
        let ids = |m: &Material| {
            m.values
                .iter()
                .map(|value| value.order)
                .collect::<std::collections::BTreeSet<_>>()
        };
        a.patterns.len() == b.patterns.len()
            && ids(a) == ids(b)
            && a.patterns.iter().zip(&b.patterns).all(|(a, b)| same(a, b))
    }
    let (Some(left), Some(right)) = (left, right) else {
        return left.is_none() && right.is_none();
    };
    let mut names = Names::default();
    let mut parse = |units: &[u16]| read_with_names(&String::from_utf16(units).ok()?, &mut names);
    match (parse(left), parse(right)) {
        (Some(a), Some(b)) => same(&a, &b),
        _ => false,
    }
}

/// Read a word from each named property of a design preset. A lookup uses
/// the first value in unsigned value-ID order and never descends into patterns.
/// Absent properties and values shorter than four bytes have no word.
pub fn material_value_words<const N: usize>(xml: &str, keys: [&str; N]) -> [Option<u32>; N] {
    let Some(material) = read(xml) else {
        return [None; N];
    };
    keys.map(|key| {
        material
            .values
            .iter()
            .filter(|value| value.name == key)
            .min_by_key(|value| value.order)
            .and_then(Value::word)
    })
}

/// Apply a sequence of root color overrides. Before the first difference
/// missing values are skipped. From that difference on, every key must
/// already exist. A borrowed result means no builder update is required.
pub fn replace_material_colors<'a, const N: usize>(
    original: &'a [u16],
    names: [&str; N],
    colors: [u32; N],
) -> Option<std::borrow::Cow<'a, [u16]>> {
    replace_colors(original, names, colors, ColorTarget::Builder)
}

/// A detached preset returns the changes already made when a later
/// channel is absent. There is no builder to update in this mode.
pub fn replace_preset_colors<'a, const N: usize>(
    original: &'a [u16],
    names: [&str; N],
    colors: [u32; N],
) -> Option<std::borrow::Cow<'a, [u16]>> {
    replace_colors(original, names, colors, ColorTarget::Detached)
}

/// The one-channel builder requires the named property to exist.
pub fn replace_required_color<'a>(
    original: &'a [u16],
    name: &str,
    color: u32,
) -> Option<std::borrow::Cow<'a, [u16]>> {
    replace_colors(original, [name], [color], ColorTarget::Required)
}

#[derive(PartialEq)]
enum ColorTarget {
    Builder,
    Detached,
    Required,
}

fn replace_colors<'a, const N: usize>(
    original: &'a [u16],
    names: [&str; N],
    colors: [u32; N],
    target: ColorTarget,
) -> Option<std::borrow::Cow<'a, [u16]>> {
    use std::borrow::Cow;
    let mut ids = Names::default();
    let Some(mut material) = String::from_utf16(original)
        .ok()
        .and_then(|xml| read_with_names(&xml, &mut ids))
    else {
        return (target != ColorTarget::Required).then_some(Cow::Borrowed(original));
    };
    let mut changed = false;
    for (name, color) in names.into_iter().zip(colors) {
        let first = material
            .values
            .iter()
            .enumerate()
            .filter(|(_, v)| v.name == name)
            .min_by_key(|(_, v)| v.order);
        if !changed
            && first
                .and_then(|(_, v)| v.word())
                .map_or(target != ColorTarget::Required, |word| word == color)
        {
            continue;
        }
        let Some((index, _)) = first else {
            if target == ColorTarget::Detached && changed {
                break;
            }
            return None;
        };
        let order = value_id(ids.intern(name), 2, &color.to_le_bytes());
        material.values.remove(index);
        if !material.values.iter().any(|v| v.order == order) {
            material.values.push(Value {
                kind: 2,
                order,
                name: name.to_owned(),
                text: format_numbers(&rgba(color.to_le_bytes())),
                bytes: color.to_le_bytes().to_vec(),
            });
        }
        changed = true;
    }
    if !changed {
        return Some(Cow::Borrowed(original));
    }
    let rewritten = serialize(material);
    (!rewritten.is_empty()).then_some(Cow::Owned(rewritten))
}

pub(super) fn compiled(node: Node) -> Vec<u16> {
    serialize(Material::from(node))
}

fn serialize(material: Material) -> Vec<u16> {
    let mut out = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\r\n<preset>");
    if material.write(&mut out, 1).is_err() {
        return Vec::new();
    }
    out.push_str("\r\n</preset>");
    out.encode_utf16().collect()
}

// Spelling is retained even though the initial hash folds ASCII case.
// Different spellings with the same hash occupy successive nonzero slots.
#[derive(Default)]
struct Names(BTreeMap<u32, String>);

impl Names {
    fn intern(&mut self, text: &str) -> u32 {
        let hash = text.bytes().fold(0x811c_9dc5u32, |h, b| {
            h.wrapping_mul(FNV_PRIME) ^ (b.to_ascii_lowercase() as i8 as u32)
        });
        let mut id = hash.max(1);
        while let Some(previous) = self.0.get(&id) {
            if previous == text {
                return id;
            }
            id = id.wrapping_add(1).max(1);
        }
        self.0.insert(id, text.to_owned());
        id
    }
}

struct Material {
    name: String,
    resource: Tgi,
    variable: String,
    values: Vec<Value>,
    patterns: Vec<Material>,
}

struct Value {
    kind: u32,
    order: u32,
    name: String,
    text: String,
    // Preserve the typed input for queries before XML formatting rounds it.
    bytes: Vec<u8>,
}

impl From<Node> for Material {
    fn from(node: Node) -> Self {
        // Binary entries are already ordered. Their explicit types also
        // distinguish numeric text from a scalar or a packed color.
        let values = node
            .values
            .into_iter()
            .enumerate()
            .map(|(index, (name, value))| {
                let text = match value {
                    Property::Text(text) => text,
                    Property::Color(bytes) => format_numbers(&rgba(bytes)),
                    Property::Key(key) => format!("key:{}", key.unwrap_or(NULL_KEY)),
                    Property::Numbers(numbers) => format_numbers(&numbers),
                    Property::Flag(flag) => (flag != 0).to_string(),
                };
                Value {
                    // A presentation-only value, never sent to the binary writer.
                    kind: 0,
                    order: index as u32,
                    name,
                    text,
                    bytes: Vec::new(),
                }
            })
            .collect();
        Self {
            name: node.name,
            resource: node.template.unwrap_or(NULL_KEY),
            variable: node.variable,
            values,
            patterns: node.patterns.into_iter().map(Self::from).collect(),
        }
    }
}

/// Translate template and texture keys in one pass. A package's original
/// keys and the local mounted keys may overlap, including in child patterns.
pub fn remap_design_keys(xml: &[u16], keys: &BTreeMap<Tgi, Tgi>) -> Option<Vec<u16>> {
    fn visit(node: &mut Material, keys: &BTreeMap<Tgi, Tgi>) {
        if let Some(&key) = keys.get(&node.resource) {
            node.resource = key;
        }
        for value in &mut node.values {
            if let Some(key) = resource_key(&value.text).and_then(|k| keys.get(&k)) {
                value.text = format!("key:{key}");
            }
        }
        for child in &mut node.patterns {
            visit(child, keys);
        }
    }
    let mut material = read(&String::from_utf16(xml).ok()?)?;
    visit(&mut material, keys);
    Some(serialize(material))
}

pub(super) fn inputs(text: &str) -> Option<crate::objd::Material> {
    use crate::{objd, types};
    fn visit(node: &Material, out: &mut objd::Material) {
        if node.resource.type_id == types::XML && !out.templates.contains(&node.resource) {
            out.templates.push(node.resource)
        }
        for value in &node.values {
            let Some(key) = resource_key(&value.text) else {
                continue;
            };
            if matches!(key.type_id, types::DDS | types::IMAG_PNG | types::TXTC) {
                out.textures.push(key);
                if objd::is_diffuse_input(objd::ComplateString::Inline(value.name.as_bytes())) {
                    out.diffuse.push(key);
                }
            }
        }
        for child in &node.patterns {
            visit(child, out)
        }
    }
    let mut out = objd::Material::default();
    visit(&read(text)?, &mut out);
    Some(out)
}

fn read(xml: &str) -> Option<Material> {
    read_with_names(xml, &mut Names::default())
}

fn read_with_names(xml: &str, names: &mut Names) -> Option<Material> {
    let mut reader = Reader::from_str(xml.trim_start_matches('\u{feff}'));
    reader.config_mut().expand_empty_elements = true;
    let mut stack = vec![Material::empty()];
    let mut depth = 0usize;
    let mut started = false;
    // XML errors discard the tree. A material callback can instead stop
    // the reader early and leave the entries it has already created.
    loop {
        match reader.read_event().ok()? {
            Event::Start(element) => {
                depth += 1;
                started = true;
                let tag = element.name();
                let tag = tag.as_ref();
                if tag.eq_ignore_ascii_case(b"pattern") {
                    if stack.len() >= 32 {
                        return None;
                    }
                    stack.push(Material::empty());
                }
                let material = stack.last_mut()?;
                if tag.eq_ignore_ascii_case(b"complate") || tag.eq_ignore_ascii_case(b"pattern") {
                    if !material.configure(&element, names)? {
                        break;
                    }
                } else if tag.eq_ignore_ascii_case(b"value") {
                    let (name, text) = value_attributes(&element)?;
                    let Some(value) = Value::parse(name, text, names) else {
                        break;
                    };
                    material.values.push(value);
                }
            }
            Event::End(tag) => {
                depth = depth.checked_sub(1)?;
                if tag.name().as_ref().eq_ignore_ascii_case(b"pattern") {
                    let pattern = stack.pop()?;
                    stack.last_mut()?.patterns.push(pattern);
                }
            }
            Event::Eof if started && depth == 0 => break,
            Event::DocType(_) | Event::Eof => return None,
            _ => {}
        }
    }
    while stack.len() > 1 {
        let pattern = stack.pop()?;
        stack.last_mut()?.patterns.push(pattern);
    }
    stack.pop()
}

impl Material {
    fn empty() -> Self {
        Self {
            name: String::new(),
            resource: NULL_KEY,
            variable: String::new(),
            values: Vec::new(),
            patterns: Vec::new(),
        }
    }

    fn configure(&mut self, element: &BytesStart<'_>, names: &mut Names) -> Option<bool> {
        let mut named = false;
        for attribute in element.attributes() {
            let attribute = attribute.ok()?;
            let value = attribute.normalized_value(XmlVersion::Implicit1_0).ok()?;
            let key = attribute.key.as_ref();
            if key.eq_ignore_ascii_case(b"name") {
                names.intern(&value);
                self.name = value.into_owned();
                named = true;
            } else if key.eq_ignore_ascii_case(b"variable") {
                names.intern(&value);
                self.variable = value.into_owned();
            } else if key.eq_ignore_ascii_case(b"reskey") {
                let Some(resource) = resource_key(&value) else {
                    return Some(false);
                };
                self.resource = resource;
            }
        }
        if self.resource.instance == 0 {
            if !named {
                return Some(false);
            }
            self.resource = Tgi {
                type_id: crate::types::XML,
                group: 0,
                instance: self
                    .name
                    .bytes()
                    .fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| {
                        hash.wrapping_mul(0x0100_0000_01b3)
                            ^ (byte.to_ascii_lowercase() as i8 as i64 as u64)
                    }),
            };
        }
        Some(true)
    }

    fn write(mut self, out: &mut String, depth: usize) -> fmt::Result {
        let indent = "  ".repeat(depth);
        let tag = if depth == 1 { "complate" } else { "pattern" };
        write!(
            out,
            "\r\n{indent}<{tag} name=\"{}\" reskey=\"key:{}\"",
            escape(&self.name),
            self.resource
        )?;
        if depth > 1 {
            write!(out, " variable=\"{}\"", escape(&self.variable))?;
        }
        if self.values.is_empty() && self.patterns.is_empty() {
            out.push_str("/>");
            return Ok(());
        }
        out.push('>');
        self.values.sort_by_key(|value| value.order);
        for value in self.values {
            if value.name.is_empty() {
                return Err(fmt::Error);
            }
            write!(
                out,
                "\r\n{indent}  <value key=\"{}\" value=\"{}\"/>",
                escape(&value.name),
                escape(&value.text)
            )?;
        }
        for pattern in self.patterns {
            pattern.write(out, depth + 1)?;
        }
        write!(out, "\r\n{indent}</{tag}>")
    }
}

pub fn resource_key(text: &str) -> Option<Tgi> {
    // The separators are mandatory. Each field consumes its leading hex digits.
    fn field(text: &str) -> u64 {
        let text = text.trim_start();
        let digits = text.strip_prefix(['+', '-']).unwrap_or(text);
        let digits = digits
            .strip_prefix("0x")
            .or_else(|| digits.strip_prefix("0X"))
            .unwrap_or(digits);
        let number = digits
            .chars()
            .map_while(|c| c.to_digit(16))
            .fold(0u64, |value, digit| {
                value.saturating_mul(16).saturating_add(u64::from(digit))
            });
        if text.starts_with('-') {
            number.wrapping_neg()
        } else {
            number
        }
    }
    let text = text.strip_prefix("key:").unwrap_or(text);
    let (kind, tail) = text.split_once(':')?;
    let (group, instance) = tail.split_once(':')?;
    Some(Tgi {
        type_id: field(kind) as u32,
        group: field(group) as u32,
        instance: field(instance),
    })
}

// The reader takes the first two attributes in source order.
fn value_attributes(element: &BytesStart<'_>) -> Option<(String, String)> {
    let mut attributes = element.attributes();
    let mut next = || {
        attributes
            .next()?
            .ok()?
            .normalized_value(XmlVersion::Implicit1_0)
            .ok()
            .map(|v| v.into_owned())
    };
    Some((next()?, next()?))
}

fn value_id(key: u32, kind: u32, payload: &[u8]) -> u32 {
    key.to_le_bytes()
        .into_iter()
        .chain(payload.iter().copied())
        .fold(FNV_PRIME ^ kind, |h, b| {
            h.wrapping_mul(FNV_PRIME) ^ u32::from(b)
        })
}

impl Value {
    fn word(&self) -> Option<u32> {
        self.bytes.first_chunk().copied().map(u32::from_le_bytes)
    }

    fn parse(name: String, value: String, names: &mut Names) -> Option<Self> {
        let key = names.intern(&name);
        let mut payload = Vec::new();
        let (kind, text) = if value.starts_with("key:") {
            let key = resource_key(&value)?;
            payload.extend(key.instance.to_le_bytes());
            payload.extend(key.type_id.to_le_bytes());
            payload.extend(key.group.to_le_bytes());
            (3, format!("key:{key}"))
        } else if value.eq_ignore_ascii_case("true") || value.eq_ignore_ascii_case("false") {
            let flag = value.eq_ignore_ascii_case("true");
            payload.push(u8::from(flag));
            (7, flag.to_string())
        } else if value.as_bytes().first().is_some_and(u8::is_ascii_digit) {
            numbers(&value, &mut payload)
        } else {
            payload.extend(names.intern(&value).to_le_bytes());
            (1, value)
        };
        // Value IDs use FNV-1 seeded with one, over the type byte, the
        // interned key and the in-memory bytes of the typed value.
        let order = value_id(key, kind, &payload);
        Some(Self {
            kind,
            order,
            name,
            text,
            bytes: payload,
        })
    }
}

// A leading digit selects numeric processing for the entire value. Once
// selected, each component accepts a sign and ignores trailing text.
fn number(field: &str) -> f32 {
    fn digits(bytes: &[u8]) -> &[u8] {
        &bytes[bytes.iter().take_while(|b| b.is_ascii_digit()).count()..]
    }
    fn unsigned(bytes: &[u8]) -> &[u8] {
        match bytes {
            [b'+' | b'-', rest @ ..] => rest,
            _ => bytes,
        }
    }
    let field = field.trim_start();
    let mut rest = digits(unsigned(field.as_bytes()));
    if let [b'.', fraction @ ..] = rest {
        rest = digits(fraction);
    }
    if let [b'e' | b'E', exponent @ ..] = rest {
        let exponent = unsigned(exponent);
        if exponent.first().is_some_and(u8::is_ascii_digit) {
            rest = digits(exponent);
        }
    }
    field[..field.len() - rest.len()].parse().unwrap_or(0.0)
}

fn numbers(value: &str, payload: &mut Vec<u8>) -> (u32, String) {
    let mut components = [0.0f32; 4];
    let mut count = 0;
    for (out, field) in components.iter_mut().zip(value.split(',')) {
        *out = number(field);
        count += 1;
    }
    let kind = if count == 4 {
        // Convert RGBA to the stored ARGB word, then expand each byte for XML.
        let [r, g, b, a] = components.map(|v| (v * 255.0).round_ties_even() as i32 as u32);
        let color = (a << 24) | (r << 16) | (g << 8) | b;
        payload.extend(color.to_le_bytes());
        components = rgba(color.to_le_bytes());
        2
    } else {
        for v in &components[..count] {
            payload.extend(v.to_le_bytes());
        }
        count as u32 + 3
    };
    (kind, format_numbers(&components[..count]))
}

fn rgba([b, g, r, a]: [u8; 4]) -> [f32; 4] {
    [r, g, b, a].map(|v| f32::from(v) * (1.0 / 255.0))
}

fn format_numbers(components: &[f32]) -> String {
    let mut text = String::new();
    for v in components {
        if !text.is_empty() {
            text.push(',');
        }
        let rounded = (f64::from(*v) * 10000.0).round() / 10000.0;
        write!(text, "{rounded:.4}").unwrap();
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn design_comparison_uses_shared_names_and_recurses_in_pattern_order() {
        let compare = |a: &str, b: &str| {
            let input = |s: &str| s.encode_utf16().collect::<Vec<_>>();
            design_presets_equal(Some(&input(a)), Some(&input(b)))
        };
        let a = r#"<complate name="A"><value key="Mix" value="0.5"/><value key="Flag" value="true"/></complate>"#;
        let b = r#"<complate name="B"><value key="Flag" value="TRUE"/><value key="Mix" value="0.5000"/></complate>"#;
        assert!(compare(a, b));
        assert!(!compare(a, &b.replace("Mix", "mix")));
        assert!(!compare(a, &b.replace("0.5000", "0.50001")));
        let top = |first, second| {
            format!(
                r#"<complate name="A"><pattern name="P"><value key="V" value="{first}"/></pattern><pattern name="P"><value key="V" value="{second}"/></pattern></complate>"#
            )
        };
        assert!(!compare(&top(1, 2), &top(2, 1)));
        assert!(compare(&top(1, 2), &top(1, 2)));
        assert!(design_presets_equal(None, None));
        assert!(!design_presets_equal(None, Some(&[])));
        assert!(!compare("", ""));
        assert!(!compare("<broken", "<broken"));
    }

    #[test]
    fn unchanged_hair_preserves_original_text_and_missing_early_keys() {
        let xml: Vec<_> = r#"<complate name="a"><value key="Last" value="1,0,0,1"/></complate>"#
            .encode_utf16()
            .collect();
        let same = replace_material_colors(&xml, ["Absent", "Last"], [7, 0xffff0000]).unwrap();
        assert!(matches!(same, std::borrow::Cow::Borrowed(_)));
        assert_eq!(same.as_ref(), xml);
        let changed = replace_material_colors(&xml, ["Absent", "Last"], [7, 0x80123456]).unwrap();
        let text = String::from_utf16(&changed).unwrap();
        assert_eq!(
            material_value_words(&text, ["Absent", "Last"]),
            [None, Some(0x80123456)]
        );
        assert!(replace_material_colors(&xml, ["Last", "Absent"], [0, 7]).is_none());
    }

    #[test]
    fn color_replacement_uses_root_values_and_keeps_non_color_fields_and_patterns() {
        let xml: Vec<_> = r#"<preset><complate name="a">
            <value key="A" value="0,0,0,1"/><value key="B" value="1,1,1,1"/>
            <value key="Flag" value="true"/>
            <pattern name="b" variable="Inner"><value key="A" value="1,0,0,1"/></pattern>
            </complate></preset>"#
            .encode_utf16()
            .collect();
        let colors = [0x11223344, 0x8090ff02];
        let result = replace_material_colors(&xml, ["A", "B"], colors).unwrap();
        let text = String::from_utf16(&result).unwrap();
        assert_eq!(material_value_words(&text, ["A", "B"]), colors.map(Some));
        assert!(text.contains(r#"key="Flag" value="true""#));
        assert!(text.contains(r#"key="A" value="1.0000,0.0000,0.0000,1.0000""#));
        assert_eq!(material_xml(&bytes(&text)), result.as_ref());
    }

    fn bytes(s: &str) -> Vec<u8> {
        s.encode_utf16().flat_map(u16::to_le_bytes).collect()
    }

    fn convert(s: &str) -> String {
        String::from_utf16(&material_xml(&bytes(s))).unwrap()
    }

    #[test]
    fn serializes_typed_values_in_unsigned_hash_order_before_patterns() {
        let xml = r#"<preset><complate reskey="key:1:2:3" name="Test">
        <pattern variable="Slot" name="P" reskey="key:a:b:c" />
        <value key="A" value="True"/>
        <value key="B" value="false"/>
        <value key="C" value="0,0.5,1,1"/>
        <value key="D" value="a&amp;b"/>
        <value key="E" value="1.25"/>
        <value key="F" value="key:1:2:3"/>
        <value key="G" value="-0.5"/>
        </complate></preset>"#;
        let expected = [
            r#"<?xml version="1.0" encoding="UTF-8"?>"#,
            "<preset>",
            r#"  <complate name="Test" reskey="key:00000001:00000002:0000000000000003">"#,
            r#"    <value key="F" value="key:00000001:00000002:0000000000000003"/>"#,
            r#"    <value key="C" value="0.0000,0.5020,1.0000,1.0000"/>"#,
            r#"    <value key="G" value="-0.5"/>"#,
            r#"    <value key="B" value="false"/>"#,
            r#"    <value key="A" value="true"/>"#,
            r#"    <value key="D" value="a&amp;b"/>"#,
            r#"    <value key="E" value="1.2500"/>"#,
            r#"    <pattern name="P" reskey="key:0000000A:0000000B:000000000000000C" variable="Slot"/>"#,
            "  </complate>",
            "</preset>",
        ].join("\r\n");
        assert_eq!(convert(xml), expected);
    }

    #[test]
    fn name_fallback_and_escaped_text_preserve_nested_pattern_order() {
        let xml = r#"<preset><complate name="A">
        <pattern name="A" variable="&lt;B&gt;"><value key="k" value="1, -0.5,2.8"/></pattern>
        <pattern name="B" variable="&apos;&quot;"><value key="k" value="3e-2,1"/></pattern>
        </complate></preset>"#;
        let result = convert(xml);
        assert!(result.contains(r#"name="A" reskey="key:0333406C:00000000:AF63BD4C8601B7BE""#));
        assert!(result.contains(r#"variable="&lt;B&gt;">"#));
        assert!(result.contains(r#"variable="&apos;&quot;">"#));
        assert!(result.contains(r#"value="1.0000,-0.5000,2.8000""#));
        assert!(result.contains(r#"value="0.0300,1.0000""#));
        assert!(result.find("1.0000,-0.5000").unwrap() < result.find("0.0300").unwrap());
    }

    #[test]
    fn a_stopped_material_callback_keeps_only_the_tree_read_so_far() {
        let input = r#"<preset><complate name="A">
          <value key="item" value="key:0x1:2:af!"/>
          <value key="count" value="2.5px"/>
          <pattern name="P" variable="test" reskey="bad">
            <value key="ignored" value="true"/>
          </pattern>
        </complate></preset>"#;
        let result = convert(input);
        assert!(result.contains(r#"value="key:00000001:00000002:00000000000000AF""#));
        assert!(result.contains(r#"value="2.5000""#));
        assert!(
            result.contains(r#"reskey="key:00000000:00000000:0000000000000000" variable="test"/>"#)
        );
        assert!(!result.contains("ignored"));
        assert_eq!(
            convert(r#"<complate name="T"><value key="" value="1"/></complate>"#),
            ""
        );
    }

    #[test]
    fn failed_reads_keep_the_original_utf16_units() {
        for xml in [
            "",
            "<preset>",
            "<preset><complate name='A'/></invalid>",
            "<complate name='A'><value key='B' value='1'/>",
        ] {
            assert_eq!(convert(xml), xml);
        }
        assert_eq!(material_xml(&[0, 0xd8]), [0xd800]);
    }
}
