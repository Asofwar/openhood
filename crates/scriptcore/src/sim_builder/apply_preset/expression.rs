//! Design preset values pass through a typed property store before
//! substitution. Arithmetic in braces is evaluated after all substitutions.

use oh_dbpf::Tgi;

pub(super) fn key(text: &str) -> Option<Tgi> {
    let raw = if text.get(..4)?.eq_ignore_ascii_case("key:") {
        &text[4..]
    } else {
        text
    };
    let (kind, suffix) = raw.split_once(':')?;
    let (group, instance) = suffix.split_once(':')?;
    Some(Tgi {
        type_id: u32::from_str_radix(kind, 16).ok()?,
        group: u32::from_str_radix(group, 16).ok()?,
        instance: u64::from_str_radix(instance, 16).ok()?,
    })
}

pub(super) fn value(raw: &str) -> Option<String> {
    if raw.get(..4).is_some_and(|s| s.eq_ignore_ascii_case("key:")) {
        return key(raw).map(|k| format!("key:{k}"));
    }
    if raw.eq_ignore_ascii_case("true") {
        return Some("True".into());
    }
    if raw.eq_ignore_ascii_case("false") {
        return Some("False".into());
    }
    if !raw.as_bytes().first().is_some_and(u8::is_ascii_digit) {
        return Some(raw.to_owned());
    }
    let mut components = raw
        .split(',')
        .take(4)
        .map(|s| decimal(s.trim_start()).0)
        .collect::<Vec<_>>();
    if let [r, g, b, a] = components.as_slice() {
        // The preset stores a packed color. Round to nearest even in byte
        // space before formatting the components for the template.
        let byte = |v: f32| (12_582_912. + v * 255.).to_bits().wrapping_sub(0x4b40_0000);
        let argb = (byte(*a) << 24) | (byte(*r) << 16) | (byte(*g) << 8) | byte(*b);
        let [a, r, g, b] = argb.to_be_bytes();
        components.copy_from_slice(&[r, g, b, a].map(|c| f32::from(c) * (1. / 255.)));
    }
    Some(
        components
            .iter()
            .map(|n| format!("{n:.4}"))
            .collect::<Vec<_>>()
            .join(","),
    )
}

pub(super) fn expand<'a>(raw: &str, lookup: impl Fn(&str) -> &'a str) -> Option<String> {
    let mut text = raw.to_owned();
    // Stop cyclic or unbounded substitutions in untrusted templates.
    let mut budget = 4096;
    while let Some(start) = text.find("($") {
        let rest = &text[start + 2..];
        let end = rest.find(')')?;
        let replacement = lookup(&rest[..end]);
        if budget == 0 || text.len().checked_add(replacement.len())? > 1 << 20 {
            return None;
        }
        budget -= 1;
        text.replace_range(start..start + 3 + end, replacement);
    }
    let mut result = String::new();
    let mut rest = text.as_str();
    while let Some((before, suffix)) = rest.split_once('{') {
        let (formula, tail) = suffix.split_once('}')?;
        let n = Formula(formula).evaluate(0, 0)?;
        result.push_str(before);
        result.push_str(&format!("{n:.6}"));
        rest = tail;
    }
    result.push_str(rest);
    Some(result)
}

// Returns the numerical prefix and the number of bytes consumed.
fn decimal(text: &str) -> (f32, usize) {
    let sign = usize::from(matches!(text.as_bytes().first(), Some(b'+' | b'-')));
    let mut n = sign
        + text[sign..]
            .bytes()
            .take_while(|b| b.is_ascii_digit() || *b == b'.')
            .count();
    if let Some(b'e' | b'E') = text.as_bytes().get(n) {
        let start = n + 1 + usize::from(matches!(text.as_bytes().get(n + 1), Some(b'+' | b'-')));
        let digits = text[start..].bytes().take_while(u8::is_ascii_digit).count();
        if digits != 0 {
            n = start + digits;
        }
    }
    (text[..n].parse().unwrap_or_default(), n)
}

struct Formula<'a>(&'a str);

impl Formula<'_> {
    fn eat(&mut self, token: char) -> bool {
        self.0 = self.0.trim_start();
        self.0.strip_prefix(token).is_some_and(|rest| {
            self.0 = rest;
            true
        })
    }

    fn evaluate(&mut self, precedence: u8, depth: u8) -> Option<f32> {
        if depth >= 64 {
            return None;
        }
        self.0 = self.0.trim_start();
        let mut n = if self.eat('-') {
            -self.evaluate(4, depth + 1)?
        } else if self.eat('+') {
            self.evaluate(4, depth + 1)?
        } else if self.eat('(') {
            let n = self.evaluate(0, depth + 1)?;
            self.eat(')').then_some(n)?
        } else if self.0.starts_with(|ch: char| ch.is_ascii_alphabetic()) {
            self.function(depth + 1)?
        } else {
            let (value, consumed) = decimal(self.0);
            self.0 = self.0.get(consumed..)?;
            value
        };
        loop {
            self.0 = self.0.trim_start();
            let (left, right) = match self.0.as_bytes().first() {
                Some(b'+' | b'-') => (1, 2),
                Some(b'*' | b'/' | b'%') => (2, 3),
                Some(b'^') => (3, 3),
                _ => return Some(n),
            };
            if left < precedence {
                return Some(n);
            }
            let op = self.0.as_bytes()[0];
            self.0 = &self.0[1..];
            let rhs = self.evaluate(right, depth + 1)?;
            n = match op {
                b'+' => n + rhs,
                b'-' => n - rhs,
                b'*' => n * rhs,
                b'/' => n / rhs,
                b'%' => n.rem_euclid(rhs),
                _ => n.powf(rhs),
            };
        }
    }

    fn function(&mut self, depth: u8) -> Option<f32> {
        let len = self
            .0
            .bytes()
            .take_while(|b| b.is_ascii_alphanumeric() || *b == b'_')
            .count();
        let name = &self.0[..len];
        self.0 = &self.0[len..];
        match name {
            "pi" => return Some(std::f32::consts::PI),
            "e" => return Some(std::f32::consts::E),
            _ => {}
        }
        if !self.eat('(') {
            return Some(0.);
        }
        let mut args = [0.; 5];
        let mut count = 0;
        loop {
            *args.get_mut(count)? = self.evaluate(0, depth)?;
            count += 1;
            if self.eat(')') {
                break;
            }
            if !self.eat(',') {
                return None;
            }
        }
        let x = args[0];
        let y = args[1];
        Some(match name {
            "vectorSel" => {
                let index = args[count - 1] as i32;
                args[..count - 1].get(index as usize).copied().unwrap_or(0.)
            }
            "abs" => x.abs(),
            "sqrt" => x.sqrt(),
            "sqr" => x * x,
            "exp" => x.exp(),
            "log" => x.ln(),
            "sin" => x.sin(),
            "cos" => x.cos(),
            "tan" => x.tan(),
            "asin" => x.asin(),
            "acos" => x.acos(),
            "atan" => x.atan(),
            "atan2" => x.atan2(y),
            "sind" => x.to_radians().sin(),
            "cosd" => x.to_radians().cos(),
            "tand" => x.to_radians().tan(),
            "dasin" => x.asin().to_degrees(),
            "dacos" => x.acos().to_degrees(),
            "datan" => x.atan().to_degrees(),
            "datan2" => x.atan2(y).to_degrees(),
            "floor" => x.floor(),
            "ceil" => x.ceil(),
            "pow" => x.powf(y),
            _ => 0.,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parameters_expand_before_arithmetic_and_unknown_names_are_empty() {
        let lookup = |name: &str| match name {
            "pair" => "2, 3",
            "angle" => "45",
            "nested" => "($pair)",
            _ => "",
        };
        assert_eq!(
            expand(
                "a($missing){vectorSel(($nested), 1)*-0.25+2},{($angle)*0.5}",
                lookup
            )
            .as_deref(),
            Some("a1.250000,22.500000")
        );
        assert_eq!(expand("($x)", |_| "($x)"), None);
        assert_eq!(
            expand("{vectorSel(4,5,8)}", lookup).as_deref(),
            Some("0.000000")
        );
        assert_eq!(
            expand("{2^3^2 - (1+2)*3}", lookup).as_deref(),
            Some("503.000000")
        );
    }

    #[test]
    fn numeric_preset_fields_are_serialized_as_typed_values() {
        assert_eq!(value("FALSE").as_deref(), Some("False"));
        assert_eq!(value("-0.71234").as_deref(), Some("-0.71234"));
        assert_eq!(value("2.12501,4").as_deref(), Some("2.1250,4.0000"));
        assert_eq!(
            value("0.5,1,0,0.25").as_deref(),
            Some("0.5020,1.0000,0.0000,0.2510")
        );
        assert_eq!(
            value("key:11:0:8").as_deref(),
            Some("key:00000011:00000000:0000000000000008")
        );
        assert_eq!(value("key:bad"), None);
    }
}
