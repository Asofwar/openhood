//! Headless layout for a Text window. Use the installed stylesheet and
//! device metrics, without loading any fonts into the operating system.

use super::{
    family, lock, send_to_script, store_area, Family, PropertyValue, UiEvent, WindowRegistry,
    CAPTION_PROPERTY, WINDOWS,
};
use crate::{game_locale, ui_frame::UiFontSinkV1};
use anyhow::{ensure, Context, Result};
use oh_dbpf::Tgi;
use skrifa::{
    font::{
        attribute::{Style as Slant, Weight},
        name::NameId,
        Source,
    },
    raw::{tables::kern::SubtableKind, TableProvider},
    Font, GlyphId,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Mutex, OnceLock},
};
use unicode_linebreak::{linebreaks, BreakOpportunity};

const TEXT_FONT: u32 = 0xeec1_b00e;
const TEXT_BORDER: u32 = 0x6f43_fcce;
const STYLESHEET: u32 = 0x025c_90a6;
const FONT: u32 = 0x062e_9ee0;
const DPI: f32 = 96.;

mod headline;
pub(crate) use headline::headline as effect_headline;

#[derive(Clone, Default)]
struct Style {
    family: String,
    pixels: f32,
    line_spacing: f32,
    spacing: f32,
    bold: bool,
    italic: bool,
    horizontal_align: u32,
    vertical_align: u32,
    no_wrap: bool,
    overflow: u32,
}

#[derive(Default)]
struct SheetSpec {
    fonts: Vec<String>,
    styles: BTreeMap<u32, Style>,
}

fn quoted(value: &str) -> &str {
    value.trim().trim_matches('"')
}

/// Leave an unknown keyword unresolved on this style only. A derived
/// declaration can still override it.
fn keyword(value: &str, choices: &[&str]) -> u32 {
    choices
        .iter()
        .position(|&s| s == value)
        .map_or(u32::MAX, |n| n as u32)
}

fn pixels(value: &str) -> Result<f32> {
    let (number, scale) = match value.strip_suffix("pt") {
        Some(points) => (points, DPI / 72.),
        None => (value.strip_suffix("px").unwrap_or(value), 1.),
    };
    let pixels = number.trim().parse::<f32>()? * scale;
    ensure!(pixels.is_finite() && pixels >= 0., "invalid text size");
    Ok(pixels)
}

/// Parse the UI's named style declarations. A base name refers to an
/// earlier declaration. Raster effects can also add horizontal space.
fn parse_styles(css: &str) -> Result<SheetSpec> {
    let mut sheet = SheetSpec::default();
    let mut names = BTreeMap::new();
    let mut effects = BTreeMap::new();
    let css = css
        .lines()
        .map(|line| line.split("//").next().unwrap_or_default())
        .collect::<Vec<_>>()
        .join("\n");
    for block in css.split('}').map(str::trim).filter(|s| !s.is_empty()) {
        let (heading, body) = block.split_once('{').context("missing style body")?;
        let mut parts = heading.split(';');
        let selector = parts.next_back().context("missing style selector")?;
        for command in parts.map(str::trim) {
            if let Some(name) = command.strip_prefix("@font") {
                sheet.fonts.push(quoted(name).to_owned());
            } else if command.starts_with("@effect") {
                let mut args = command.split('"');
                let key = args.nth(1).context("missing effect name")?;
                let advance = command
                    .lines()
                    .find_map(|line| line.trim().strip_prefix("SetGlyphHSpace"))
                    .map(|values| {
                        values
                            .split_whitespace()
                            .try_fold(0., |acc, s| Ok::<_, anyhow::Error>(acc + pixels(s)?))
                    })
                    .transpose()?
                    .unwrap_or_default();
                effects.insert(key, advance);
            }
        }
        let (head, mut style) = if let Some((head, parent)) = selector.split_once(':') {
            let id = names.get(parent.trim()).context("unknown parent style")?;
            (
                head,
                sheet
                    .styles
                    .get(id)
                    .context("missing parent style")?
                    .clone(),
            )
        } else {
            (selector, Style::default())
        };
        let (name, id) = head
            .trim()
            .strip_suffix(')')
            .and_then(|s| s.split_once('('))
            .context("missing style id")?;
        let id = super::number(id.trim().as_bytes()).context("invalid style id")?;
        for declaration in body.split(';').map(str::trim).filter(|s| !s.is_empty()) {
            let (key, value) = declaration.split_once(':').context("missing style value")?;
            let value = value.trim();
            match key.trim() {
                "font-family" => style.family = quoted(value).to_owned(),
                "font-size" => style.pixels = pixels(value)?,
                "font-weight" => style.bold = value == "bold",
                "font-style" => style.italic = value == "italic",
                "text-align" => {
                    style.horizontal_align = keyword(value, &["left", "center", "right", "justify"])
                }
                "text-valign" => {
                    style.vertical_align = keyword(value, &["top", "middle", "bottom"])
                }
                "text-overflow-mode" => {
                    style.overflow = keyword(value, &["none", "clip", "ellipsis"])
                }
                "wrap-option" => style.no_wrap = value == "no-wrap",
                "line-spacing" if value == "normal" => style.line_spacing = 0.,
                "line-spacing" => style.line_spacing = pixels(value)?,
                "font-effect" => {
                    let (_, effect) = value
                        .split_once(char::is_whitespace)
                        .context("missing effect")?;
                    style.spacing = *effects.get(quoted(effect)).context("unknown font effect")?;
                }
                _ => {}
            }
        }
        names.insert(name.trim(), id);
        sheet.styles.insert(id, style);
    }
    Ok(sheet)
}

fn resource(type_id: u32, name: &str) -> Tgi {
    Tgi {
        type_id,
        group: 0,
        instance: game_locale::string_key(&name.encode_utf16().collect::<Vec<_>>()),
    }
}

fn sheet_name(locale: &str) -> &'static str {
    match locale {
        "zh-cn" => "TextStylesSChinese",
        "zh-tw" => "TextStylesTChinese",
        "ja-jp" => "TextStylesJapanese",
        "ko-kr" => "TextStylesKorean",
        "th-th" => "TextStylesThai",
        "el-gr" | "pl-pl" | "ru-ru" | "cs-cz" | "hu-hu" => "TextStylesWestern",
        _ => "TextStyles",
    }
}

struct Face {
    font: Font,
    names: Vec<String>,
    bold: bool,
    italic: bool,
}

impl Face {
    fn new(bytes: Vec<u8>) -> Option<Self> {
        let font = Font::new(bytes, 0)?;
        let names: Vec<_> = [
            NameId::FAMILY_NAME,
            NameId::FULL_NAME,
            NameId::POSTSCRIPT_NAME,
            NameId::TYPOGRAPHIC_FAMILY_NAME,
        ]
        .into_iter()
        .filter_map(|id| Some(font.names().get(id)?.english_or_first()?.name().to_string()))
        .collect();
        if names.is_empty() || font.units_per_em() == 0 {
            return None;
        }
        let attrs = font.default_attributes();
        Some(Self {
            font,
            names,
            bold: attrs.weight >= Weight::SEMI_BOLD,
            italic: attrs.style != Slant::Normal,
        })
    }

    fn matches(&self, family: &str) -> bool {
        self.names
            .iter()
            .any(|name| name.eq_ignore_ascii_case(family))
    }

    fn advance(&self, glyph: GlyphId, pixels: f32) -> f32 {
        if let Some(&width) = self
            .font
            .tables()
            .hdmx()
            .ok()
            .and_then(|table| table.record_for_size(pixels.round() as u8))
            .and_then(|record| record.widths().get(glyph.to_u32() as usize))
        {
            return f32::from(width);
        }
        self.font
            .glyph_metrics()
            .scaled_f32(pixels)
            .h_advance(glyph)
            .round()
    }

    fn kerning(&self, left: GlyphId, right: GlyphId, pixels: f32) -> f32 {
        let Ok(kern) = self.font.tables().kern() else {
            return 0.;
        };
        let units = kern
            .subtables()
            .flatten()
            .filter(|table| table.is_horizontal() && !table.is_cross_stream())
            .filter_map(|table| match table.kind().ok()? {
                SubtableKind::Format0(pairs) => pairs.kerning(left, right),
                SubtableKind::Format2(pairs) => pairs.kerning(left, right),
                SubtableKind::Format3(pairs) => pairs.kerning(left, right),
                _ => None,
            })
            .sum::<i32>();
        (units as f32 * pixels / f32::from(self.font.units_per_em())).round()
    }
}

pub(super) struct Sheet {
    faces: Vec<Face>,
    styles: BTreeMap<u32, Style>,
}

impl Sheet {
    fn load_configured(read: impl Fn(Tgi) -> Option<Vec<u8>>) -> Result<Self> {
        let locale =
            String::from_utf16_lossy(&game_locale::service_locale(&game_locale::configured()));
        Self::load(&locale, read).with_context(|| format!("stylesheet {locale}"))
    }

    pub(super) fn load(locale: &str, read: impl Fn(Tgi) -> Option<Vec<u8>>) -> Result<Self> {
        let bytes =
            read(resource(STYLESHEET, sheet_name(locale))).context("missing UI stylesheet")?;
        let text = std::str::from_utf8(&bytes)?.trim_start_matches('\u{feff}');
        let sheet = parse_styles(text)?;
        let faces = sheet
            .fonts
            .iter()
            .filter_map(|name| Face::new(read(resource(FONT, name))?))
            .collect();
        Ok(Self {
            faces,
            styles: sheet.styles,
        })
    }

    pub(super) fn metrics(&self, id: u32) -> Option<TextMetrics<'_>> {
        let style = self.styles.get(&id)?;
        let face = self
            .faces
            .iter()
            .filter(|face| face.matches(&style.family))
            .min_by_key(|face| (face.italic != style.italic, face.bold != style.bold))?;
        let line_spacing = if style.line_spacing != 0. {
            style.line_spacing
        } else {
            let line = face.font.metrics().scaled_f32(style.pixels).h_line()?;
            line.ascender.ceil() - line.descender.floor()
        };
        let metrics = TextMetrics {
            family: &face.names[0],
            pixels: style.pixels,
            bold: face.bold,
            italic: face.italic,
            horizontal_align: style.horizontal_align,
            vertical_align: style.vertical_align,
            word_wrap: if style.no_wrap { 0 } else { 4 },
            overflow: style.overflow,
            line_spacing,
            spacing: style.spacing,
            faces: &self.faces,
        };
        (metrics.horizontal_align != u32::MAX
            && metrics.vertical_align != u32::MAX
            && metrics.overflow != u32::MAX
            && metrics.pixels > 0.
            && metrics.line_spacing > 0.)
            .then_some(metrics)
    }
}

pub(super) struct TextMetrics<'a> {
    pub(super) family: &'a str,
    pub(super) pixels: f32,
    pub(super) line_spacing: f32,
    pub(super) bold: bool,
    pub(super) italic: bool,
    pub(super) horizontal_align: u32,
    pub(super) vertical_align: u32,
    pub(super) word_wrap: u32,
    pub(super) overflow: u32,
    spacing: f32,
    faces: &'a [Face],
}

fn installed_sheet() -> Option<&'static Sheet> {
    static SHEET: OnceLock<Sheet> = OnceLock::new();
    if SHEET.get().is_none() {
        let sheet = Sheet::load_configured(|key| {
            Some(crate::resources::installed_bytes(key).ok()??.into_owned())
        })
        .ok()?;
        let _ = SHEET.set(sheet);
    }
    SHEET.get()
}

pub(super) fn style_metrics(id: u32) -> Option<TextMetrics<'static>> {
    installed_sheet()?.metrics(id)
}

/// Use the same locale, package precedence and loaded faces as text measurement.
#[allow(unsafe_code)]
#[no_mangle]
pub extern "system" fn oh_visit_ui_font_v1(
    id: u32,
    sink: Option<UiFontSinkV1>,
    context: *mut std::ffi::c_void,
) -> i32 {
    let Some(style) = style_metrics(id) else {
        return 0;
    };
    style.visit_fonts(|bytes| {
        if let Some(sink) = sink {
            sink(context, bytes.as_ptr(), bytes.len());
        }
    })
}

impl<'a> TextMetrics<'a> {
    fn primary_index(&self) -> Option<usize> {
        self.faces.iter().position(|face| {
            face.matches(self.family) && face.bold == self.bold && face.italic == self.italic
        })
    }

    fn visit_fonts(&self, mut send: impl FnMut(&'a [u8])) -> i32 {
        let Some(index) = self.primary_index() else {
            return 0;
        };
        for face in self.faces {
            // Face::new always constructs a font from a complete byte buffer.
            let Source::Blob(bytes) = face.font.source() else {
                return -1;
            };
            send(bytes);
        }
        i32::try_from(index + 1).unwrap_or(-1)
    }

    pub(super) fn measure(&self, text: &str, width: Option<f32>) -> Option<f32> {
        let width = width.map(|width| {
            if self.word_wrap == 0 {
                f32::INFINITY
            } else {
                width
            }
        });
        let primary = self.primary_index()?;
        measure_text(text, width, self.line_spacing, |line| {
            let mut total = 0.;
            let mut previous: Option<(&Face, GlyphId)> = None;
            for ch in line.chars() {
                let Some((index, glyph)) = pick_glyph(ch, primary, self.faces.len(), |face, ch| {
                    self.faces[face].font.charmap().map_unicode(ch)
                }) else {
                    continue;
                };
                if glyph == GlyphId::NOTDEF {
                    trace_missing_glyph(ch, self.family);
                }
                let face = &self.faces[index];
                if let Some((last, left)) = previous {
                    if std::ptr::eq(last, face) {
                        total += face.kerning(left, glyph, self.pixels);
                    }
                }
                total += face.advance(glyph, self.pixels) + self.spacing;
                previous = Some((face, glyph));
            }
            Some(total)
        })
    }
}

/// Control characters and invisible format characters (soft hyphen, zero
/// width spaces and joiners, word joiner, byte order mark) take no width.
fn zero_width(ch: char) -> bool {
    ch.is_control()
        || matches!(
            ch,
            '\u{AD}' | '\u{200B}'..='\u{200F}' | '\u{2060}' | '\u{FEFF}'
        )
}

/// Try the primary face, then every face in stylesheet order. A character
/// that no face maps takes the primary face's missing glyph, index 0, which
/// the OpenType `cmap` rules reserve for unmapped characters. A zero-width
/// character has no glyph.
fn pick_glyph(
    ch: char,
    primary: usize,
    faces: usize,
    map: impl Fn(usize, char) -> Option<GlyphId>,
) -> Option<(usize, GlyphId)> {
    if zero_width(ch) {
        return None;
    }
    let found = std::iter::once(primary)
        .chain(0..faces)
        .find_map(|face| Some((face, map(face, ch)?)));
    Some(found.unwrap_or((primary, GlyphId::NOTDEF)))
}

/// Name each character measured with the missing glyph once under
/// `OPENHOOD_QUERY_TRACE`, so its real width can be checked.
fn trace_missing_glyph(ch: char, family: &str) {
    static SEEN: Mutex<BTreeSet<char>> = Mutex::new(BTreeSet::new());
    if std::env::var_os("OPENHOOD_QUERY_TRACE").is_some()
        && SEEN.lock().is_ok_and(|mut seen| seen.insert(ch))
    {
        eprintln!("TEXT_NOTDEF char=U+{:04X} family={family}", u32::from(ch));
    }
}

/// Width is the longest unconstrained line. Height is the sum of line
/// spacings after wrapping in the actual content area.
fn measure_text(
    text: &str,
    width: Option<f32>,
    line_spacing: f32,
    advance: impl Fn(&str) -> Option<f32>,
) -> Option<f32> {
    let Some(limit) = width else {
        return text.split_terminator('\n').try_fold(0f32, |widest, line| {
            Some(widest.max(advance(line.trim_end_matches('\r'))?))
        });
    };
    let mut height = 0.;
    let mut line = 0.;
    let mut start = 0;
    for (end, kind) in linebreaks(text) {
        let part =
            text[start..end].trim_end_matches(['\r', '\n', '\u{0085}', '\u{2028}', '\u{2029}']);
        let word = part.trim_end_matches(' ');
        let size = advance(word)?;
        if line > 0. && line + size > limit {
            height += line_spacing;
            line = 0.;
        }
        if size <= limit {
            line += size;
        } else {
            // A single word may be wider than the available width.
            for (offset, ch) in word.char_indices() {
                let amount = advance(&word[offset..offset + ch.len_utf8()])?;
                if line > 0. && line + amount > limit {
                    height += line_spacing;
                    line = 0.;
                }
                line += amount;
            }
        }
        if kind == BreakOpportunity::Mandatory {
            height += line_spacing;
            line = 0.;
        } else {
            line += advance(&part[word.len()..])?;
        }
        start = end;
    }
    Some(height)
}

pub(crate) fn text_auto_size(handle: u32, height: bool) {
    if !resize_with(
        &WINDOWS,
        &send_to_script,
        handle,
        height,
        |font, text, width| style_metrics(font)?.measure(text, width),
    ) {
        crate::saved_native_reader::record_unimplemented("UIManager_TextAutoSizeImpl");
    }
    let mut registry = lock(&WINDOWS);
    if registry
        .windows
        .get(&handle)
        .is_some_and(|window| family(window) == Family::Text)
    {
        registry.invalidate(handle);
    }
}

fn resize_with(
    windows: &Mutex<WindowRegistry>,
    events: &dyn Fn(UiEvent),
    handle: u32,
    height: bool,
    measure: impl FnOnce(u32, &str, Option<f32>) -> Option<f32>,
) -> bool {
    let registry = lock(windows);
    let Some(window) = registry.windows.get(&handle) else {
        return true;
    };
    if family(window) != Family::Text || !window.attached {
        return true;
    }
    let Some(caption) = window.string_field(CAPTION_PROPERTY) else {
        return false;
    };
    if caption.is_empty() {
        return true;
    }
    let Some(mut area) = registry.requested(handle) else {
        return false;
    };
    let [left, top, right, bottom] = match window.properties.get(&TEXT_BORDER) {
        Some(PropertyValue::Rect(rect)) => *rect,
        None => [0.; 4],
        _ => return false,
    };
    let font = match window.properties.get(&TEXT_FONT) {
        Some(PropertyValue::Unsigned(id)) => *id,
        None => 1,
        _ => return false,
    };
    let width = if height {
        let Some(actual) = window.actual else {
            return false;
        };
        Some(actual[2] - actual[0] - right - left)
    } else {
        None
    };
    let text = caption.to_owned();
    drop(registry);
    let Some(size) = measure(font, &text, width) else {
        return false;
    };
    if height {
        area[3] = bottom + top + size + area[1];
    } else {
        area[2] = right + size + left + area[0];
    }
    store_area(windows, events, handle, area)
}

/// Standalone font tests have no managed XML host to mount the boot VFS.
/// Keep their real UI package local to each test, outside the process cache.
#[cfg(test)]
fn installed_ui_reader() -> Result<impl Fn(Tgi) -> Option<Vec<u8>>> {
    let game = std::env::var_os("OPENHOOD_GAME_DIR").context("OPENHOOD_GAME_DIR")?;
    let package =
        oh_dbpf::Package::open(std::path::Path::new(&game).join("Game/Bin/UI/UI.package"))?;
    Ok(move |key| {
        let entry = package.entries().iter().find(|entry| entry.tgi == key)?;
        Some(package.read(entry).ok()?.into_owned())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::windows::{
        add_child, AREA_CHANGE_MESSAGE, AREA_PROPERTY, MAIN_WINDOW, TEXT_CLASS, WINDOW_CLASS,
    };
    use std::cell::RefCell;

    #[test]
    fn styles_inherit_without_mutating_the_base_and_resolve_effect_spacing() -> Result<()> {
        let css = r#"
            // ignored { }
            @font "Test A";
            @effectName "outline" "
                SetGlyphHSpace 1 3
            ";
            Body(0) { font-family:"Test A"; font-size:12pt; line-spacing:18; }
            Child(0x1a): Body { font-weight:bold; font-style:italic; font-effect:effectName "outline"; }
            Caption(6): Child { text-align:center; text-valign:middle; wrap-option:no-wrap; text-overflow-mode:ellipsis; }
            Detail(7): Caption { text-align:right; }
            Other(2): Body {font-size:10px; line-spacing:normal;}
        "#;
        let spec = parse_styles(css)?;
        assert_eq!(spec.fonts, ["Test A"]);
        let base = &spec.styles[&0];
        assert_eq!(
            (base.family.as_str(), base.pixels, base.line_spacing),
            ("Test A", 16., 18.)
        );
        assert!(!base.bold && !base.italic);
        let child = &spec.styles[&26];
        assert_eq!(
            (
                child.horizontal_align,
                child.vertical_align,
                child.no_wrap,
                child.overflow
            ),
            (0, 0, false, 0)
        );
        let caption = &spec.styles[&6];
        assert_eq!(
            (
                caption.horizontal_align,
                caption.vertical_align,
                caption.no_wrap,
                caption.overflow
            ),
            (1, 1, true, 2)
        );
        let detail = &spec.styles[&7];
        assert_eq!(
            (
                detail.horizontal_align,
                detail.vertical_align,
                detail.no_wrap,
                detail.overflow
            ),
            (2, 1, true, 2)
        );
        assert!(child.bold && child.italic);
        assert_eq!(child.spacing, 4.);
        assert_eq!(child.family, "Test A");
        assert_eq!(spec.styles[&2].pixels, 10.);
        assert_eq!(spec.styles[&2].line_spacing, 0.);
        assert_eq!(spec.styles[&2].spacing, 0.);
        assert!(parse_styles("Missing(3): Absent {font-size:12pt;}").is_err());
        assert!(parse_styles("Broken(3){font-family:x;font-size:NaNpt;}").is_err());
        Ok(())
    }

    #[test]
    fn a_character_missing_from_every_face_uses_the_primary_missing_glyph() {
        // Face 0 maps 'a' to glyph 3, face 1 maps 'b' to glyph 4.
        let map = |face: usize, ch: char| match (face, ch) {
            (0, 'a') => Some(GlyphId::new(3)),
            (1, 'b') => Some(GlyphId::new(4)),
            _ => None,
        };
        assert_eq!(
            ['a', 'b', '\u{1F600}'].map(|ch| pick_glyph(ch, 1, 2, map)),
            [
                Some((0, GlyphId::new(3))),
                Some((1, GlyphId::new(4))),
                Some((1, GlyphId::NOTDEF))
            ]
        );
    }

    #[test]
    fn control_and_invisible_format_characters_take_no_glyph() {
        let map = |_: usize, _: char| Some(GlyphId::new(5));
        assert_eq!(
            ['\t', '\u{AD}', '\u{200B}', '\u{FEFF}'].map(|ch| pick_glyph(ch, 0, 1, map)),
            [None; 4]
        );
    }

    #[test]
    fn measure_uses_the_widest_line_and_preserves_blank_lines() {
        let measure = |text: &str, width| {
            measure_text(text, width, 13., |line| {
                Some(
                    line.chars()
                        .map(|ch| match ch {
                            'i' => 1.,
                            ' ' => 2.,
                            _ => 4.,
                        })
                        .sum(),
                )
            })
        };
        assert_eq!(measure("iii\nAB\n", None), Some(8.));
        assert_eq!(measure("iii\r\n\r\nЖ", Some(40.)), Some(39.));
        assert_eq!(measure("ii AB", Some(12.)), Some(13.));
        assert_eq!(measure("ii AB", Some(11.)), Some(26.));
        assert_eq!(measure("界月山", Some(8.)), Some(26.));
        assert_eq!(measure("ab\nc", Some(0.)), Some(39.));
        assert_eq!(measure("abcde", Some(8.)), Some(39.));
        assert_eq!(measure("", Some(40.)), Some(0.));
    }

    #[test]
    fn auto_size_reads_actual_width_and_changes_only_one_requested_edge() {
        let mut registry = WindowRegistry::new();
        let (handle, _) = registry.create(TEXT_CLASS).unwrap();
        let (plain, _) = registry.create(WINDOW_CLASS).unwrap();
        let window = registry.windows.get_mut(&handle).unwrap();
        let area = [4., 11., 108., 40.];
        window
            .properties
            .insert(AREA_PROPERTY, PropertyValue::Rect(area));
        window
            .properties
            .insert(TEXT_BORDER, PropertyValue::Rect([2., 3., 5., 6.]));
        window
            .properties
            .insert(TEXT_FONT, PropertyValue::Unsigned(12));
        window
            .properties
            .insert(CAPTION_PROPERTY, PropertyValue::Text("Пример".into()));
        let windows = Mutex::new(registry);
        let fail = |_: u32, _: &str, _: Option<f32>| panic!("nothing to measure");
        assert!(resize_with(&windows, &|_| {}, handle, true, fail));
        assert!(resize_with(&windows, &|_| {}, plain, false, fail));
        assert!(resize_with(&windows, &|_| {}, 999, false, fail));
        add_child(&windows, &|_| {}, MAIN_WINDOW, handle);
        {
            let mut registry = lock(&windows);
            let window = registry.windows.get_mut(&handle).unwrap();
            window.actual = Some([10., 20., 150., 75.]);
            window.events.insert(AREA_CHANGE_MESSAGE);
        }
        let sent = RefCell::new(Vec::new());
        let events = |event: UiEvent| {
            assert_eq!(lock(&windows).requested(handle), Some(event.area));
            sent.borrow_mut().push(event.area);
        };
        assert!(resize_with(
            &windows,
            &events,
            handle,
            true,
            |font, caption, width| {
                assert_eq!((font, caption, width), (12, "Пример", Some(133.)));
                Some(34.)
            }
        ));
        assert!(resize_with(
            &windows,
            &events,
            handle,
            false,
            |_, _, width| {
                assert_eq!(width, None);
                Some(27.)
            }
        ));
        assert!(!resize_with(&windows, &events, handle, false, |_, _, _| {
            None
        }));
        assert_eq!(*sent.borrow(), [[4., 11., 108., 54.], [4., 11., 38., 54.]]);
        lock(&windows)
            .windows
            .get_mut(&handle)
            .unwrap()
            .properties
            .remove(&CAPTION_PROPERTY);
        assert!(resize_with(&windows, &events, handle, true, fail));
    }

    #[test]
    #[ignore = "reads only Game/Bin/UI/UI.package from the local installation"]
    fn installed_styles_measure_the_text_controls_in_the_boot_trace() -> Result<()> {
        let read = &installed_ui_reader()?;
        for locale in [
            "ru-ru", "en-us", "ja-jp", "zh-cn", "zh-tw", "ko-kr", "th-th",
        ] {
            let sheet =
                Sheet::load(locale, read).with_context(|| format!("stylesheet {locale}"))?;
            let hud = sheet.metrics(0x062e_ae0b).context("HUD style")?;
            let mut published = vec![];
            let primary = hud.visit_fonts(|bytes| published.push(bytes));
            assert_eq!(published.len(), sheet.faces.len());
            assert!(primary > 0);
            let selected = Face::new(published[primary as usize - 1].to_vec()).context("font")?;
            assert_eq!(
                (selected.names[0].as_str(), selected.bold, selected.italic),
                (hud.family, hud.bold, hud.italic)
            );
            if locale == "ru-ru" {
                assert_eq!(hud.family, "Trebuchet EA");
                assert!(hud.bold && !hud.italic);
                assert!(selected.font.charmap().map_unicode('Я').is_some());
                let bytes = read(resource(FONT, "TrebuchetEAbold")).context("HUD resource")?;
                assert!(published[primary as usize - 1] == bytes);
            }
            for id in [
                1,
                0x062e_ae08,
                0x062e_ae06,
                0x062e_ae00,
                0x062e_ad04,
                0x062e_ae02,
            ] {
                let metrics = sheet
                    .metrics(id)
                    .with_context(|| format!("style {id:#x} in {locale}"))?;
                assert!(metrics.pixels > 0. && metrics.line_spacing > 0.);
                let width = metrics.measure("235", None).context("digits")?;
                assert!(width > 0.);
                assert_eq!(
                    metrics.measure("235", Some(width)),
                    Some(metrics.line_spacing)
                );
                if locale == "ru-ru" {
                    let text = "Проверка размера";
                    let width = metrics.measure(text, None).context("Cyrillic")?;
                    assert_eq!(
                        metrics.measure(text, Some(width)),
                        Some(metrics.line_spacing)
                    );
                    assert!(
                        metrics.measure(text, Some(width * 0.6)).context("wrap")?
                            > metrics.line_spacing
                    );
                }
            }
        }
        let sheet = Sheet::load("ru-ru", read)?;
        for (instance, id, height) in [
            (0x9a29_2bab_18d5_bbe4, 3, true),
            (0x9a29_2bab_18d5_bbe4, 1, true),
            (0xa72b_b6b7_b4b9_dd84, 0x2fa5_1c05, false),
            (0xa72b_b6b7_b4b9_dd84, 0x2fa5_1c06, false),
            (0x1ffa_a4a7_41a7_7f99, 0x06d3_d015, false),
            (0x5fdf_484a_28e0_f1a3, 0x8ed0_d715, false),
        ] {
            let data = read(Tgi {
                type_id: super::super::LAYOUT_TYPE,
                group: 0,
                instance,
            })
            .context("layout")?;
            let graph = super::super::parse_layout(&data)?;
            let mut registry = WindowRegistry::new();
            registry.windows.get_mut(&MAIN_WINDOW).unwrap().actual = Some([0., 0., 1280., 720.]);
            let windows = Mutex::new(registry);
            super::super::build_layout(&windows, &|_| {}, &graph, Some(MAIN_WINDOW))
                .context("layout windows")?;
            let handle = lock(&windows)
                .child(MAIN_WINDOW, id, true)
                .with_context(|| format!("missing child {id:#x}"))?;
            let before = lock(&windows).requested(handle).context("initial area")?;
            let caption = if height {
                "Проверка\nразмера\nстроки"
            } else {
                "123"
            };
            assert!(super::super::set_string_with(
                &windows,
                &|_| {},
                handle,
                CAPTION_PROPERTY,
                caption.into()
            ));
            assert!(
                resize_with(&windows, &|_| {}, handle, height, |font, text, width| sheet
                    .metrics(font)?
                    .measure(text, width)),
                "unresolved child {id:#x}"
            );
            let after = lock(&windows).requested(handle).context("sized area")?;
            assert_ne!(
                before[if height { 3 } else { 2 }],
                after[if height { 3 } else { 2 }],
                "unchanged child {id:#x}"
            );
        }
        Ok(())
    }
}
