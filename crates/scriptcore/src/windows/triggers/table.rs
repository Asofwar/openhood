//! Textual trigger maps in the installed packages. Keys use Windows virtual
//! key codes, pointer buttons use the UI input codes, and ? makes a modifier
//! optional. Trigger identifiers are map-local and may use all 32 bits.
use super::*;

pub(in crate::windows) struct Binding {
    code: i32,
    required: i32,
    optional: i32,
    pub(super) trigger: i32,
}

impl Binding {
    pub(super) fn matches(&self, code: i32, modifiers: i32) -> bool {
        let own = match code {
            16 => 1,
            17 => 2,
            18 => 4,
            _ => 0,
        };
        self.code == code && modifiers & 7 & !(self.optional | own) == self.required
    }
}

fn key(input: &str) -> Option<i32> {
    if input.len() == 1 && input.as_bytes()[0].is_ascii_alphanumeric() {
        return Some(i32::from(input.as_bytes()[0].to_ascii_uppercase()));
    }
    if let Some(n) = input.strip_prefix('f').and_then(|s| s.parse::<u8>().ok()) {
        return (1..=24).contains(&n).then_some(111 + i32::from(n));
    }
    if let Some(n) = input
        .strip_prefix("numpad")
        .and_then(|s| s.parse::<u8>().ok())
    {
        return (n < 10).then_some(96 + i32::from(n));
    }
    Some(match input {
        "backspace" => 8,
        "tab" => 9,
        "enter" => 13,
        "shiftkey" => 16,
        "controlkey" => 17,
        "altkey" => 18,
        "pause" => 19,
        "escape" => 27,
        "space" => 32,
        "pageup" => 33,
        "pagedown" => 34,
        "end" => 35,
        "home" => 36,
        "left" => 37,
        "up" => 38,
        "right" => 39,
        "down" => 40,
        "insert" => 45,
        "delete" => 46,
        "numpad*" => 106,
        "numpad+" => 107,
        "numpad-" => 109,
        "numpad." => 110,
        "numpad/" => 111,
        ";" => 186,
        "+" | "=" => 187,
        "," => 188,
        "-" => 189,
        "." => 190,
        "/" => 191,
        "`" => 192,
        "[" => 219,
        "\\" => 220,
        "]" => 221,
        "'" => 222,
        "mouse_button_left" => 1000,
        "mouse_button_middle" => 1001,
        "mouse_button_right" => 1002,
        "mouse_button_x1" => 1003,
        "mouse_button_x2" => 1004,
        "mouse_move" => 1100,
        "mouse_wheel" => 1101,
        _ => return None,
    })
}

fn parse_line(line: &str, defines: &BTreeMap<&str, i32>) -> Option<Binding> {
    let (lhs, rhs) = line.split_once('=')?;
    let rhs = rhs.trim();
    let trigger = defines
        .get(rhs)
        .copied()
        .or_else(|| number(rhs.as_bytes()).map(|v| v as i32))?;
    if trigger == 0 {
        return None;
    }
    let mut words = lhs.split_ascii_whitespace();
    let code = key(words.next_back()?)?;
    let mut required = 0;
    let mut optional = 0;
    for token in words {
        let flag = match token.trim_start_matches('?') {
            "shift" => 1,
            "control" => 2,
            "alt" => 4,
            "cont" => continue,
            _ => return None,
        };
        if token.starts_with('?') {
            optional |= flag;
        } else {
            required |= flag;
        }
    }
    Some(Binding {
        code,
        required,
        optional,
        trigger,
    })
}

pub(in crate::windows) fn parse(input: &[u8]) -> Vec<Binding> {
    let text = String::from_utf8_lossy(input).to_ascii_lowercase();
    let lines = text
        .trim_start_matches('\u{feff}')
        .lines()
        .map(|line| line.split_once("//").map_or(line, |(l, _)| l).trim());
    let defines = lines
        .clone()
        .filter_map(|line| {
            let mut words = line.strip_prefix("#define")?.split_ascii_whitespace();
            let name = words.next()?;
            let value = number(words.next()?.as_bytes())?;
            Some((name, value as i32))
        })
        .collect();
    lines
        .filter_map(|line| parse_line(line, &defines))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    #[test]
    fn modifiers_key_names_and_local_definitions() {
        let map = parse(b"// example\r\n#define Action 0xface0001\r\n?shift control F2 = ACTION // active\ncont mouse_wheel = 0x20\nignored input = 0x8\n");
        assert_eq!(map.len(), 2);
        assert!(map[0].matches(113, 2));
        assert!(map[0].matches(113, 3));
        assert!(!map[0].matches(113, 6));
        assert_eq!(map[0].trigger as u32, 0xface_0001);
        assert!(map[1].matches(1101, 0));
        assert!(!map[1].matches(1100, 0));
    }

    proptest! {
        #[test]
        fn malformed_input_is_bounded_by_the_number_of_lines(input in proptest::collection::vec(any::<u8>(), 0..1024)) {
            prop_assert!(parse(&input).len() <= 1 + input.iter().filter(|&&c| c == b'\n').count());
        }
    }
}
