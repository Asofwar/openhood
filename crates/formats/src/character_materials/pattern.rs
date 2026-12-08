use std::collections::BTreeMap;

use oh_dbpf::Tgi;
use quick_xml::{
    events::{BytesStart, Event},
    Reader,
};

use super::{
    complate::{components, parse_key},
    Error, Pattern,
};

/// A supported fabric color program with an optional channel mask.
#[derive(Debug)]
pub struct PatternPaint {
    pub base: [f32; 3],
    pub mask: Option<Tgi>,
    /// Channel index and color in the template's original draw order.
    pub layers: Vec<(usize, PatternColor)>,
}

/// Color source drawn through one channel of a fabric mask.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PatternColor {
    Solid([f32; 3]),
    Hsv { image: Tgi, shift: [f32; 3] },
}

/// Resolves masked color fills and HSV image shifts in fabric template order.
pub fn parse_pattern_paint(xml: &[u8], input: &Pattern) -> Result<Option<PatternPaint>, Error> {
    let mut reader = Reader::from_reader(xml);
    let mut path = Vec::new();
    let mut defaults = BTreeMap::new();
    let mut result = PatternPaint {
        base: [0.; 3],
        mask: None,
        layers: Vec::new(),
    };
    let (mut channel, mut has_fill) = (None, false);
    loop {
        let event = reader
            .read_event()
            .map_err(|_| Error::Invalid("fabric template XML"))?;
        let opens = matches!(event, Event::Start(_));
        match event {
            Event::Start(tag) | Event::Empty(tag) => {
                if path.len() >= 32 {
                    return Err(Error::Invalid("fabric template nesting"));
                }
                let name = tag.name();
                if path.as_slice() == [b"complate".as_slice(), b"variables"]
                    && name.as_ref() == b"param"
                {
                    let mut properties = attributes(&tag)?;
                    if let (Some(name), Some(default)) =
                        (properties.remove("name"), properties.remove("default"))
                    {
                        defaults.insert(name, default);
                    }
                }
                if path.as_slice() == [b"complate".as_slice(), b"texturePart", b"destination"]
                    && name.as_ref() == b"step"
                {
                    let props = attributes(&tag)?;
                    let get = |key: &str| props.get(key).map_or("", String::as_str);
                    let resolve = |expression| value(input, &defaults, expression);
                    if !get("enabled").is_empty()
                        || (!matches!(get("sourceRect"), "" | "0,0,1,1")
                            && get("type") != "ColorFill")
                        || !matches!(get("destRect"), "" | "0,0,1,1")
                        || !matches!(get("rotation"), "" | "0")
                    {
                        return Ok(None);
                    }
                    match get("type") {
                        "ChannelSelect" if get("colorWrite") == "Alpha" => {
                            let texture = get("texture");
                            channel = components::<4>(get("select"))
                                .and_then(single_channel)
                                .zip(resolve(texture).and_then(parse_key));
                        }
                        "ColorFill" if get("colorWrite") == "Alpha" => channel = None,
                        "ColorFill"
                            if !has_fill
                                && matches!(get("colorWrite"), "" | "Color" | "All")
                                && get("srcBlend").is_empty()
                                && get("dstBlend").is_empty() =>
                        {
                            let Some(base) = resolve(get("color")).and_then(color) else {
                                return Ok(None);
                            };
                            result.base = base;
                            has_fill = true;
                        }
                        "ColorFill" | "HSVShift"
                            if has_fill
                                && matches!(get("colorWrite"), "" | "Color" | "All")
                                && get("srcBlend") == "DestAlpha"
                                && get("dstBlend") == "InvDestAlpha"
                                && get("enableBlending") == "true" =>
                        {
                            let paint = if get("type") == "HSVShift" {
                                resolve(get("texture"))
                                    .and_then(parse_key)
                                    .zip(shift(input, &defaults, get("hsvShift")))
                                    .map(|(image, shift)| PatternColor::Hsv { image, shift })
                            } else {
                                resolve(get("color"))
                                    .and_then(color)
                                    .map(PatternColor::Solid)
                            };
                            let (Some(paint), Some((component, mask))) = (paint, channel.take())
                            else {
                                return Ok(None);
                            };
                            if result
                                .mask
                                .replace(mask)
                                .is_some_and(|previous| previous != mask)
                            {
                                return Ok(None);
                            }
                            result.layers.push((component, paint));
                        }
                        _ => return Ok(None),
                    }
                }
                if opens {
                    path.push(name.as_ref().to_vec());
                }
            }
            Event::End(_) => {
                path.pop()
                    .ok_or(Error::Invalid("fabric template close tag"))?;
            }
            Event::DocType(_) => return Err(Error::Invalid("fabric document type")),
            Event::Eof if path.is_empty() => return Ok(has_fill.then_some(result)),
            Event::Eof => return Err(Error::Invalid("unclosed fabric template XML")),
            _ => {}
        }
    }
}

fn value<'a>(
    input: &'a Pattern,
    defaults: &'a BTreeMap<String, String>,
    expression: &'a str,
) -> Option<&'a str> {
    if let Some(name) = expression
        .strip_prefix("($")
        .and_then(|name| name.strip_suffix(')'))
    {
        return input
            .values
            .get(name)
            .or_else(|| defaults.get(name))
            .map(String::as_str);
    }
    Some(expression)
}

fn color(value: &str) -> Option<[f32; 3]> {
    let [red, green, blue, alpha] = components::<4>(value)?;
    [red, green, blue, alpha]
        .into_iter()
        .all(|component| (0.0..=1.0).contains(&component))
        .then_some([red, green, blue])
}

fn shift(
    input: &Pattern,
    defaults: &BTreeMap<String, String>,
    expression: &str,
) -> Option<[f32; 3]> {
    let mut terms = expression.split(',');
    let mut shift = [0.; 3];
    for component in &mut shift {
        *component = value(input, defaults, terms.next()?.trim())?
            .trim()
            .parse::<f32>()
            .ok()?;
        if !component.is_finite() {
            return None;
        }
    }
    terms.next().is_none().then_some(shift)
}

fn single_channel(select: [f32; 4]) -> Option<usize> {
    let channel = select.iter().position(|&component| component == 1.)?;
    (select
        .iter()
        .enumerate()
        .all(|(index, &value)| index == channel || value == 0.))
    .then_some(channel)
}

fn attributes(tag: &BytesStart<'_>) -> Result<BTreeMap<String, String>, Error> {
    tag.attributes()
        .map(|attribute| {
            let attribute = attribute.map_err(|_| Error::Invalid("fabric step attribute"))?;
            let key = std::str::from_utf8(attribute.key.as_ref())
                .map_err(|_| Error::Invalid("fabric step attribute name"))?;
            let value = attribute
                .normalized_value(quick_xml::XmlVersion::Implicit1_0)
                .map_err(|_| Error::Invalid("fabric step attribute value"))?;
            Ok((key.to_owned(), value.into_owned()))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_hsv_texture_and_separate_scalar_properties() {
        let xml = br#"<complate><texturePart><destination>
        <step type="ColorFill" color="0,0,0,0"/>
        <step type="ChannelSelect" texture="($mask)" select="0,1,0,0" colorWrite="Alpha"/>
        <step type="HSVShift" texture="($image)" hsvShift="($H Bg), ($S Bg), ($V Bg)"
          colorWrite="Color" enableBlending="true" srcBlend="DestAlpha" dstBlend="InvDestAlpha"/>
        </destination></texturePart></complate>"#;
        let material = Pattern {
            template: None,
            values: [
                ("mask", "key:00B2D882:00000000:0000000000000001"),
                ("image", "key:00B2D882:00000000:0000000000000002"),
                ("H Bg", "-0.25"),
                ("S Bg", "0.5"),
                ("V Bg", "0.125"),
                ("HSVShift Bg", "1,1,1"),
            ]
            .map(|(name, value)| (name.into(), value.into()))
            .into(),
        };
        let paint = parse_pattern_paint(xml, &material).unwrap().unwrap();
        assert_eq!(paint.mask.unwrap().instance, 1);
        assert_eq!(
            paint.layers,
            [(
                1,
                PatternColor::Hsv {
                    image: parse_key(&material.values["image"]).unwrap(),
                    shift: [-0.25, 0.5, 0.125],
                }
            )]
        );
    }

    #[test]
    fn resolves_masked_paint_from_template_order_and_skips_specular_alpha() {
        let xml = br#"<complate><variables>
        <param name="blue" default="0,0,1,1"/>
        <param name="red" default="0,1,0,1"/>
        </variables><texturePart><destination>
        <step type="ColorFill" color="0,0,0,0"/>
        <step type="ChannelSelect" texture="($mask)" select="0,0,1,0" colorWrite="Alpha"/>
        <step type="ColorFill" color="($blue)" enableBlending="true" srcBlend="DestAlpha" dstBlend="InvDestAlpha"/>
        <step type="ChannelSelect" texture="($mask)" select="1,0,0,0" colorWrite="Alpha"/>
        <step type="ColorFill" color="($red)" enableBlending="true" srcBlend="DestAlpha" dstBlend="InvDestAlpha"/>
        <step type="ChannelSelect" texture="($ignoredSpecular)" select="1,0,0,0" colorWrite="Alpha"/>
        </destination></texturePart></complate>"#;
        let material = Pattern {
            template: None,
            values: [
                (
                    "mask".into(),
                    "key:00B2D882:00000000:0000000000000001".into(),
                ),
                ("red".into(), "1,0,0,1".into()),
            ]
            .into(),
        };
        let paint = parse_pattern_paint(xml, &material).unwrap().unwrap();
        assert_eq!(paint.base, [0., 0., 0.]);
        assert_eq!(paint.mask.unwrap().instance, 1);
        assert_eq!(
            paint.layers,
            [
                (2, PatternColor::Solid([0., 0., 1.])),
                (0, PatternColor::Solid([1., 0., 0.]))
            ]
        );
        let unsupported = br#"<complate><texturePart><destination><step type="HSVShift"/></destination></texturePart></complate>"#;
        assert!(parse_pattern_paint(unsupported, &material)
            .unwrap()
            .is_none());
    }
}
