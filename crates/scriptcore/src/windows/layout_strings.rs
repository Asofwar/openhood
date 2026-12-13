//! Localize string fields while importing the layout, before any script
//! can inspect or replace them.

use super::{attribute, BytesStart, Result};

/// In a LAYO resource key the type and group are hexadecimal. The instance
/// can also be written as two words with eight digits after the apostrophe.
fn instance(key: &str) -> Option<u64> {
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

/// A key takes precedence even when the value is an editor preview or
/// the localized entry is missing. Array elements carry their own type.
pub(super) fn value(
    tag: &BytesStart<'_>,
    lookup: &dyn Fn(u64) -> String,
) -> Result<Option<String>> {
    if let Some(key) = attribute(tag, b"key")? {
        let key = quick_xml::escape::unescape(std::str::from_utf8(&key)?)?;
        let text = if attribute(tag, b"type")?.as_deref() == Some(b"string") {
            instance(&key).map(lookup).unwrap_or_default()
        } else {
            String::new()
        };
        return Ok(Some(text));
    }
    Ok(attribute(tag, b"value")?.map(|bytes| String::from_utf8_lossy(&bytes).into_owned()))
}

#[cfg(test)]
mod tests {
    use super::super::*;
    use crate::game_locale::LocalizedStrings;

    #[test]
    fn keys_select_the_instance_and_unkeyed_values_stay_literal() -> Result<()> {
        let graph = parse_layout_with_strings(
            br#"<graph class="Layout" type="Layout">
            <object clsid="0x6f15f51b">
              <prop propid="0xeec1b00a" type="string" key="00000012:12345678:0123456789abcdef" value="Preview"/>
              <prop propid="0xeec1b00f" type="string" key="12:0:1234567&apos;89abcdef"/>
              <prop propid="0x05d16473" type="string" value="Ui/Caption/Example:Literal&amp;"/>
              <prop propid="0x61230000" type="string" count="6">
                <value type="string" key="12:0:1">Preview</value>
                <value>Untouched&amp;</value>
                <value type="string" key="12:0:2" value="No translation"/>
                <value value="Attribute"/>
                <value type="string" key="invalid" value="Preview"/>
                <value key="12:0:1">Preview</value>
              </prop>
            </object></graph>"#,
            &|key| match key {
                0x0123_4567_89ab_cdef => "Название".to_owned(),
                1 => "Выбор".to_owned(),
                _ => String::new(),
            },
        )?;
        let windows = Mutex::new(WindowRegistry::new());
        build_layout(&windows, &|_| {}, &graph, None).context("layout")?;
        {
            let registry = lock(&windows);
            let window = &registry.windows[&2];
            assert_eq!(window.string_field(CAPTION_PROPERTY), Some("Название"));
            assert_eq!(window.string_field(TOOLTIP_PROPERTY), Some("Название"));
            assert_eq!(
                window.string_field(0x05d1_6473),
                Some("Ui/Caption/Example:Literal&")
            );
            assert_eq!(
                window.properties[&0x6123_0000],
                PropertyValue::TextList(
                    ["Выбор", "Untouched&", "", "Attribute", "", ""]
                        .map(str::to_owned)
                        .to_vec()
                )
            );
        }
        let literal = "Ui/Caption/Example:Later";
        assert!(set_string_with(
            &windows,
            &|_| {},
            2,
            CAPTION_PROPERTY,
            literal.to_owned()
        ));
        assert_eq!(
            lock(&windows).windows[&2].string_field(CAPTION_PROPERTY),
            Some(literal)
        );
        Ok(())
    }

    #[test]
    #[ignore = "requires the base game UI and installed Russian string tables"]
    fn installed_hud_and_loading_captions_use_russian_strings() -> Result<()> {
        let game = std::env::var_os("OPENHOOD_GAME_DIR").context("OPENHOOD_GAME_DIR")?;
        let installation = oh_vfs::GameInstall::discover(std::path::Path::new(&game))?;
        let cache = tempfile::tempdir()?;
        let vfs =
            oh_vfs::Vfs::with_cache(installation.sources().to_vec(), &cache.path().join("index"))?;
        let strings = LocalizedStrings::from_vfs("ru-ru", &vfs);
        for (layout, export, controls) in [
            (
                0x5c59_2e96_01da_95a5,
                6,
                &[
                    (3, 0x218a_7bee_715f_95f3),
                    (4, 0x8c03_1bd6_94bf_8b90),
                    (5, 0x4307_e3c4_c0d9_6c88),
                ][..],
            ),
            (
                0x379d_494b_7c8b_df46,
                1,
                &[(0x1041_92a0, 0xc8b6_c4ee_c437_9863)][..],
            ),
        ] {
            let entry = vfs
                .get(&Tgi {
                    type_id: LAYOUT_TYPE,
                    group: 0,
                    instance: layout,
                })
                .context("installed layout")?;
            let graph =
                parse_layout_with_strings(&vfs.read(&entry)?, &|key| strings.layout_text(key))?;
            let windows = Mutex::new(WindowRegistry::new());
            let handle = build_layout(&windows, &|_| {}, &graph, None).context("build layout")?;
            let registry = lock(&windows);
            let root = registry
                .exported_window(handle, export)
                .context("exported window")?;
            for &(id, key) in controls {
                let control = registry.child(root, id, true).context("control")?;
                let caption = registry.windows[&control].string_field(CAPTION_PROPERTY);
                let value = strings.layout_text(key);
                assert!(
                    value.chars().any(|c| ('А'..='я').contains(&c)),
                    "missing Russian entry {key:X}"
                );
                assert!(
                    caption == Some(value.as_str()),
                    "unresolved caption {key:X}"
                );
            }
        }
        Ok(())
    }
}
