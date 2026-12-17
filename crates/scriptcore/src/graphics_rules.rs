//! Variables of `Game/Bin/GraphicsRules.sgr` that its assignments and
//! conditions compute from the machine description TS3W supplies.
//!
//! The rules are described in `docs/scriptcore/DeviceConfig.md`. A variable
//! the machine description does not give, such as everything the graphics
//! card database sets, is unknown; so is every variable assigned under a
//! condition that depends on an unknown value.

#![cfg_attr(not(native_stubs), allow(dead_code))]

use std::collections::HashMap;
pub(crate) mod options;

use anyhow::{bail, ensure, Context, Result};

/// A value of the rules language.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Value {
    Int(i64),
    Float(f64),
    Bool(bool),
    Text(String),
}

impl Value {
    fn number(&self) -> Option<f64> {
        match self {
            Self::Int(value) => Some(*value as f64),
            Self::Float(value) => Some(*value),
            Self::Bool(value) => Some(f64::from(u8::from(*value))),
            Self::Text(text) => text.trim().parse().ok(),
        }
    }

    fn truth(&self) -> bool {
        self.number().is_some_and(|value| value != 0.0)
    }

    fn text(&self) -> String {
        match self {
            Self::Int(value) => value.to_string(),
            Self::Float(value) => value.to_string(),
            Self::Bool(value) => u8::from(*value).to_string(),
            Self::Text(text) => text.clone(),
        }
    }

    fn integer(&self) -> Option<i64> {
        match self {
            Self::Int(value) => Some(*value),
            Self::Bool(value) => Some(i64::from(*value)),
            other => other.number().map(|value| value.trunc() as i64),
        }
    }
}

/// Variables after running the rules; `None` marks an unknown value.
pub(crate) type Variables = HashMap<String, Option<Value>>;

#[derive(Clone, Copy, PartialEq)]
enum Branch {
    /// The running branch of a condition that held.
    Running,
    /// Looking for a branch whose condition holds.
    Searching,
    /// A branch already ran; the rest are skipped.
    Done,
    /// Inside a skipped branch: the whole chain is skipped.
    Skipped,
    /// The chain depends on an unknown value: every branch runs and makes
    /// what it assigns unknown.
    Unknown,
}

/// Runs the assignments (`set`, `seti`, `setb`) and conditions (`if`,
/// `elseif`, `else`, `endif`) of the rules over the given machine variables.
/// Other statements assign nothing and are skipped.
pub(crate) fn run(rules: &str, machine: Variables) -> Result<Variables> {
    run_with(rules, machine, |_, _, _, _| Ok(()))
}

fn run_with(
    rules: &str,
    machine: Variables,
    mut visit: impl FnMut(&str, &str, &Variables, bool) -> Result<()>,
) -> Result<Variables> {
    let mut variables = machine;
    let mut chains: Vec<Branch> = Vec::new();
    for (number, line) in rules.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let (word, rest) = statement(line);
        let running = chains
            .iter()
            .all(|branch| matches!(branch, Branch::Running | Branch::Unknown));
        let unknown = chains.contains(&Branch::Unknown);
        let context = || format!("GraphicsRules line {}", number + 1);
        match word {
            "if" => chains.push(if !running {
                Branch::Skipped
            } else if unknown {
                Branch::Unknown
            } else {
                match evaluate(rest, &variables).with_context(context)? {
                    Some(value) if value.truth() => Branch::Running,
                    Some(_) => Branch::Searching,
                    None => Branch::Unknown,
                }
            }),
            "elseif" | "else" => {
                let branch = chains.last_mut().with_context(context)?;
                *branch = match *branch {
                    Branch::Running | Branch::Done => Branch::Done,
                    Branch::Searching if word == "else" => Branch::Running,
                    Branch::Searching => match evaluate(rest, &variables).with_context(context)? {
                        Some(value) if value.truth() => Branch::Running,
                        Some(_) => Branch::Searching,
                        None => Branch::Unknown,
                    },
                    other => other,
                };
            }
            "endif" => {
                chains.pop().with_context(context)?;
            }
            "set" | "seti" | "setb" if running => {
                let (name, expression) =
                    rest.split_once(char::is_whitespace).with_context(context)?;
                let value = if unknown {
                    None
                } else if word == "set" && is_word(expression.trim()) {
                    Some(Value::Text(expression.trim().to_owned()))
                } else {
                    match evaluate(expression, &variables).with_context(context)? {
                        None => None,
                        Some(value) => Some(match word {
                            "seti" => Value::Int(value.integer().with_context(context)?),
                            "setb" => Value::Bool(value.truth()),
                            _ => Value::Text(value.text()),
                        }),
                    }
                };
                variables.insert(name.to_owned(), value);
            }
            _ if running => visit(word, rest, &variables, unknown).with_context(context)?,
            _ => {}
        }
    }
    ensure!(chains.is_empty(), "GraphicsRules leaves a condition open");
    Ok(variables)
}

/// The leading keyword of a line and the rest; `if(` counts as `if`.
fn statement(line: &str) -> (&str, &str) {
    let end = line
        .find(|c: char| c.is_whitespace() || c == '(')
        .unwrap_or(line.len());
    (&line[..end], line[end..].trim_start())
}

fn is_word(text: &str) -> bool {
    !text.is_empty()
        && text.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        && !text.starts_with(|c: char| c.is_ascii_digit())
}

#[derive(Clone, Debug, PartialEq)]
enum Token {
    Number(f64, bool),
    Text(String),
    Variable(String),
    Word(String),
    Symbol(&'static str),
}

fn tokens(text: &str) -> Result<Vec<Token>> {
    let mut tokens = Vec::new();
    let mut chars = text.char_indices().peekable();
    while let Some(&(start, c)) = chars.peek() {
        if c.is_whitespace() {
            chars.next();
        } else if c == '"' {
            chars.next();
            let mut value = String::new();
            loop {
                match chars.next() {
                    Some((_, '"')) => break,
                    Some((_, c)) => value.push(c),
                    None => bail!("unterminated string"),
                }
            }
            tokens.push(Token::Text(value));
        } else if c == '$' {
            chars.next();
            let braced = chars.next_if(|&(_, c)| c == '{').is_some();
            let mut name = String::new();
            while let Some(&(_, c)) = chars.peek() {
                if !(c.is_ascii_alphanumeric() || c == '_') {
                    break;
                }
                name.push(c);
                chars.next();
            }
            ensure!(
                !braced || chars.next().is_some_and(|(_, c)| c == '}'),
                "unterminated ${{"
            );
            ensure!(!name.is_empty(), "empty variable name");
            tokens.push(Token::Variable(name));
        } else if c.is_ascii_digit() || c == '.' {
            let mut end = start;
            while let Some(&(index, c)) = chars.peek() {
                if !(c.is_ascii_alphanumeric() || c == '.') {
                    break;
                }
                end = index + c.len_utf8();
                chars.next();
            }
            let literal = &text[start..end];
            let value = match literal.strip_prefix("0x") {
                Some(hex) => i64::from_str_radix(hex, 16)? as f64,
                None => literal.parse()?,
            };
            tokens.push(Token::Number(value, !literal.contains('.')));
        } else if c.is_ascii_alphabetic() || c == '_' {
            let mut end = start;
            while let Some(&(index, c)) = chars.peek() {
                if !(c.is_ascii_alphanumeric() || c == '_') {
                    break;
                }
                end = index + 1;
                chars.next();
            }
            tokens.push(Token::Word(text[start..end].to_owned()));
        } else {
            let rest = &text[start..];
            let symbol = [
                "==", "!=", "<=", ">=", "<", ">", "(", ")", ",", "+", "-", "*", "/",
            ]
            .into_iter()
            .find(|symbol| rest.starts_with(symbol))
            .with_context(|| format!("unexpected {c:?}"))?;
            for _ in 0..symbol.len() {
                chars.next();
            }
            tokens.push(Token::Symbol(symbol));
        }
    }
    Ok(tokens)
}

/// Evaluates an expression; `None` when it depends on an unknown value.
fn evaluate(text: &str, variables: &Variables) -> Result<Option<Value>> {
    let tokens = tokens(text)?;
    let mut parser = Parser {
        tokens: &tokens,
        at: 0,
        variables,
    };
    let value = parser.or()?;
    ensure!(parser.at == tokens.len(), "trailing tokens in {text:?}");
    Ok(value)
}

struct Parser<'a> {
    tokens: &'a [Token],
    at: usize,
    variables: &'a Variables,
}

type Known = Option<Value>;

impl Parser<'_> {
    fn peek(&self) -> Option<&Token> {
        self.tokens.get(self.at)
    }

    fn take(&mut self) -> Option<&Token> {
        let token = self.tokens.get(self.at);
        self.at += 1;
        token
    }

    fn word(&mut self, word: &str) -> bool {
        let found = matches!(self.peek(), Some(Token::Word(w)) if w == word);
        self.at += usize::from(found);
        found
    }

    fn symbol(&mut self, symbol: &str) -> bool {
        let found = matches!(self.peek(), Some(Token::Symbol(s)) if *s == symbol);
        self.at += usize::from(found);
        found
    }

    fn or(&mut self) -> Result<Known> {
        let mut left = self.and()?;
        while self.word("or") {
            let right = self.and()?;
            left = match (left, right) {
                (Some(a), _) if a.truth() => Some(Value::Bool(true)),
                (_, Some(b)) if b.truth() => Some(Value::Bool(true)),
                (Some(_), Some(_)) => Some(Value::Bool(false)),
                _ => None,
            };
        }
        Ok(left)
    }

    fn and(&mut self) -> Result<Known> {
        let mut left = self.not()?;
        while self.word("and") {
            let right = self.not()?;
            left = match (left, right) {
                (Some(a), _) if !a.truth() => Some(Value::Bool(false)),
                (_, Some(b)) if !b.truth() => Some(Value::Bool(false)),
                (Some(_), Some(_)) => Some(Value::Bool(true)),
                _ => None,
            };
        }
        Ok(left)
    }

    fn not(&mut self) -> Result<Known> {
        if self.word("not") {
            return Ok(self.not()?.map(|value| Value::Bool(!value.truth())));
        }
        self.comparison()
    }

    fn comparison(&mut self) -> Result<Known> {
        let left = self.sum()?;
        for symbol in ["==", "!=", "<=", ">=", "<", ">"] {
            if self.symbol(symbol) {
                let right = self.sum()?;
                let (Some(a), Some(b)) = (left, right) else {
                    return Ok(None);
                };
                let order = match (a.number(), b.number()) {
                    (Some(a), Some(b)) => a.partial_cmp(&b),
                    _ => Some(a.text().cmp(&b.text())),
                };
                let holds = match symbol {
                    "==" => order == Some(std::cmp::Ordering::Equal),
                    "!=" => order != Some(std::cmp::Ordering::Equal),
                    "<=" => order.is_some_and(|o| o.is_le()),
                    ">=" => order.is_some_and(|o| o.is_ge()),
                    "<" => order.is_some_and(|o| o.is_lt()),
                    _ => order.is_some_and(|o| o.is_gt()),
                };
                return Ok(Some(Value::Bool(holds)));
            }
        }
        Ok(left)
    }

    fn sum(&mut self) -> Result<Known> {
        let mut left = self.product()?;
        loop {
            let symbol = if self.symbol("+") {
                "+"
            } else if self.symbol("-") {
                "-"
            } else {
                return Ok(left);
            };
            let right = self.product()?;
            left = arithmetic(left, right, symbol)?;
        }
    }

    fn product(&mut self) -> Result<Known> {
        let mut left = self.unary()?;
        loop {
            let symbol = if self.symbol("*") {
                "*"
            } else if self.symbol("/") {
                "/"
            } else {
                return Ok(left);
            };
            let right = self.unary()?;
            left = arithmetic(left, right, symbol)?;
        }
    }

    fn unary(&mut self) -> Result<Known> {
        if self.symbol("-") {
            let value = self.unary()?;
            return arithmetic(Some(Value::Int(0)), value, "-");
        }
        self.primary()
    }

    fn primary(&mut self) -> Result<Known> {
        let token = self.take().cloned().context("missing operand")?;
        Ok(match token {
            Token::Number(value, true) => Some(Value::Int(value as i64)),
            Token::Number(value, false) => Some(Value::Float(value)),
            Token::Text(text) => self.interpolate(&text),
            Token::Variable(name) => self.variables.get(&name).cloned().flatten(),
            Token::Symbol("(") => {
                let value = self.or()?;
                ensure!(self.symbol(")"), "missing )");
                value
            }
            Token::Word(word) if word == "true" => Some(Value::Bool(true)),
            Token::Word(word) if word == "false" => Some(Value::Bool(false)),
            Token::Word(function) => {
                ensure!(self.symbol("("), "{function} is not a function call");
                let mut arguments = Vec::new();
                if !self.symbol(")") {
                    loop {
                        arguments.push(self.or()?);
                        if self.symbol(")") {
                            break;
                        }
                        ensure!(self.symbol(","), "missing , in {function}");
                    }
                }
                call(&function, arguments)?
            }
            Token::Symbol(symbol) => bail!("unexpected {symbol}"),
        })
    }

    /// `${name}` inside a string is replaced by the variable's text.
    fn interpolate(&self, text: &str) -> Known {
        let mut result = String::new();
        let mut rest = text;
        while let Some(start) = rest.find("${") {
            result.push_str(&rest[..start]);
            let end = rest[start..].find('}')? + start;
            let value = self
                .variables
                .get(&rest[start + 2..end])
                .cloned()
                .flatten()?;
            result.push_str(&value.text());
            rest = &rest[end + 1..];
        }
        result.push_str(rest);
        Some(Value::Text(result))
    }
}

fn arithmetic(left: Known, right: Known, symbol: &str) -> Result<Known> {
    let (Some(a), Some(b)) = (left, right) else {
        return Ok(None);
    };
    if let (Value::Int(a), Value::Int(b)) = (&a, &b) {
        return Ok(Some(Value::Int(match symbol {
            "+" => a.wrapping_add(*b),
            "-" => a.wrapping_sub(*b),
            "*" => a.wrapping_mul(*b),
            _ => {
                ensure!(*b != 0, "division by zero");
                a / b
            }
        })));
    }
    let (a, b) = (
        a.number().context("non-numeric operand")?,
        b.number().context("non-numeric operand")?,
    );
    Ok(Some(Value::Float(match symbol {
        "+" => a + b,
        "-" => a - b,
        "*" => a * b,
        _ => a / b,
    })))
}

fn call(function: &str, arguments: Vec<Known>) -> Result<Known> {
    let Some(arguments) = arguments.into_iter().collect::<Option<Vec<_>>>() else {
        return Ok(None);
    };
    Ok(match (function, arguments.as_slice()) {
        ("round", [value]) => Some(Value::Int(
            value.number().context("round of a non-number")?.round() as i64,
        )),
        ("match", [text, pattern]) => Some(Value::Bool(glob(&text.text(), &pattern.text()))),
        ("versionLessThan", [a, b]) => {
            let version = |value: &Value| {
                let mut numbers = [0u32; 4];
                for (slot, part) in numbers.iter_mut().zip(value.text().split('.')) {
                    *slot = part.parse().ok()?;
                }
                Some(numbers)
            };
            version(a).zip(version(b)).map(|(a, b)| Value::Bool(a < b))
        }
        _ => bail!("unsupported GraphicsRules function {function}"),
    })
}

/// `*` matches any run of characters and `?` any one character.
fn glob(text: &str, pattern: &str) -> bool {
    let (text, pattern): (Vec<char>, Vec<char>) =
        (text.chars().collect(), pattern.chars().collect());
    let mut matches = vec![false; text.len() + 1];
    matches[0] = true;
    for &p in &pattern {
        let mut next = vec![false; text.len() + 1];
        if p == '*' {
            let mut any = false;
            for (index, slot) in next.iter_mut().enumerate() {
                any |= matches[index];
                *slot = any;
            }
        } else {
            for index in 0..text.len() {
                next[index + 1] = matches[index] && (p == '?' || p == text[index]);
            }
        }
        matches = next;
    }
    matches[text.len()]
}

/// Machine properties available to the processor rules.
pub(crate) struct Processor {
    /// Vendor string of CPUID leaf 0 (`cpu`).
    pub(crate) vendor: String,
    /// `~MHz` of `CentralProcessor\0` (`cpuSpeed`).
    pub(crate) speed: i64,
    /// Processors seen by a 32-bit process (`cpuCount`).
    pub(crate) count: i64,
    /// CPUID leaf 1 base family and model (`cpuFamily`, `cpuModel`).
    pub(crate) family: i64,
    pub(crate) model: i64,
    /// `GetVersionExA` major version (`osMajorVersion`).
    pub(crate) os_major: i64,
}

/// `DeviceConfig_GetProcessorLevel` converts the resulting `cpuLevel` with `atol`.
pub(crate) fn processor_inputs(processor: &Processor) -> Variables {
    [
        ("cpu", Value::Text(processor.vendor.clone())),
        ("cpuSpeed", Value::Int(processor.speed)),
        ("cpuCount", Value::Int(processor.count)),
        ("cpuFamily", Value::Int(processor.family)),
        ("cpuModel", Value::Int(processor.model)),
        ("osMajorVersion", Value::Int(processor.os_major)),
        ("forcedCpuLevel", Value::Text("0".to_owned())),
    ]
    .into_iter()
    .map(|(name, value)| (name.to_owned(), Some(value)))
    .collect()
}

pub(crate) fn processor_level(rules: &str, processor: &Processor) -> Result<Option<i32>> {
    let machine = processor_inputs(processor);
    let variables = run(rules, machine)?;
    Ok(variables
        .get("cpuLevel")
        .cloned()
        .flatten()
        .and_then(|value| value.integer())
        .map(|value| value as i32))
}

#[cfg(test)]
mod tests {
    use super::*;

    const CPU_RULES: &str = r#"
set ConfigGroup Config
include "GraphicsCards.sgr"
if (not $isCardFound)
   set cardName $cardNameText
endif
seti cpuLevelUber       4
seti cpuLevelHigh       3
seti cpuLevelMedium     2
seti cpuLevelLow        1
seti cpuCutoffLow 2500
seti cpuCutoffMed 2900
seti cpuCutoffHigh 3700
seti adjustedCPU $cpuSpeed
setb pentium4 false
if (match("${cpu}", "*GenuineIntel*"))
    seti cpuCutoffLow 2300
    seti cpuCutoffMed 2700
    seti cpuCutoffHigh 3600
endif
if ( match("${cpu}", "GenuineIntel") and ($cpuFamily == 15) and ($cpuModel >= 0) and ($cpuModel <= 6))
    setb pentium4 true
endif
if ($cpuCount >= 2)
    if ($pentium4)
    	seti adjustedCPU (round($adjustedCPU * 1.1667))
    else
        seti adjustedCPU (round($adjustedCPU * 1.3334))
    endif
else
    seti adjustedCPU (round($adjustedCPU * 1))
endif
if ($osMajorVersion >= 6)
     seti adjustedCPU (($adjustedCPU)-(400))
endif
if ($adjustedCPU <= $cpuCutoffLow)
    seti cpuLevel $cpuLevelLow
elseif ($adjustedCPU <= $cpuCutoffMed)
    seti cpuLevel $cpuLevelMedium
elseif ($adjustedCPU <= $cpuCutoffHigh)
    seti cpuLevel $cpuLevelHigh
else
    seti cpuLevel $cpuLevelUber
endif
if ($cardLevel > 2)
    seti cpuBoost 1
endif
if ($forcedCpuLevel > 0)
  seti cpuLevel $forcedCpuLevel
endif
"#;

    fn processor(vendor: &str, speed: i64, count: i64, family: i64) -> Processor {
        Processor {
            vendor: vendor.to_owned(),
            speed,
            count,
            family,
            model: 2,
            os_major: 6,
        }
    }

    #[test]
    fn processor_level_follows_the_rules_for_the_machine() {
        let level = |p: &Processor| processor_level(CPU_RULES, p).unwrap();
        // The P01 machine: 3187 MHz, 32 processors: 4250 - 400 = 3850.
        assert_eq!(level(&processor("GenuineIntel", 3187, 32, 6)), Some(4));
        // round(2200 * 1.3334) - 400 = 2533 lies in Intel's medium band.
        assert_eq!(level(&processor("GenuineIntel", 2200, 2, 6)), Some(2));
        // One processor keeps the speed: 2600 - 400 = 2200 is low for Intel.
        assert_eq!(level(&processor("GenuineIntel", 2600, 1, 6)), Some(1));
        // Other vendors keep the default cutoffs: 2850 * 1.3334 - 400 = 3400.
        assert_eq!(level(&processor("AuthenticAMD", 2850, 4, 15)), Some(3));
        // A Pentium 4 gains less: round(3000 * 1.1667) - 400 = 3100.
        assert_eq!(level(&processor("GenuineIntel", 3000, 2, 15)), Some(3));
    }

    #[test]
    fn unknown_values_spread_only_to_what_they_decide() {
        let variables = run(CPU_RULES, Variables::new()).unwrap();
        assert_eq!(variables["cpuLevel"], None);
        assert_eq!(variables["cpuLevelHigh"], Some(Value::Int(3)));
        // The Intel cutoffs depend on the unknown vendor.
        assert_eq!(variables["cpuCutoffMed"], None);
        // `cardName` is assigned under an unknown card database condition.
        assert_eq!(variables["cardName"], None);
        assert_eq!(variables["ConfigGroup"], Some(Value::Text("Config".into())));
        let machine = processor_level(CPU_RULES, &processor("GenuineIntel", 3187, 32, 6));
        assert_eq!(machine.unwrap(), Some(4));
        let variables = run(
            CPU_RULES,
            [("cardLevel".to_owned(), None)].into_iter().collect(),
        )
        .unwrap();
        assert_eq!(variables.get("cpuBoost"), Some(&None));
    }

    /// The installed rules give the level the game logged on the P01 machine
    /// (`DeviceConfig.log`: CPU 4, CPU Speed 3187, Adjusted CPU 3850).
    #[test]
    fn installed_rules_rate_the_p01_processor_as_the_game_did() {
        let Some(game) = std::env::var_os("OPENHOOD_GAME_DIR") else {
            return;
        };
        let path = std::path::Path::new(&game).join("Game/Bin/GraphicsRules.sgr");
        let Ok(bytes) = std::fs::read(path) else {
            return;
        };
        let rules = String::from_utf8_lossy(&bytes);
        let variables = run(
            &rules,
            [
                ("cpu", Value::Text("GenuineIntel".into())),
                ("cpuSpeed", Value::Int(3187)),
                ("cpuCount", Value::Int(32)),
                ("cpuFamily", Value::Int(6)),
                ("cpuModel", Value::Int(7)),
                ("osMajorVersion", Value::Int(6)),
                ("forcedCpuLevel", Value::Text("0".into())),
            ]
            .into_iter()
            .map(|(name, value)| (name.to_owned(), Some(value)))
            .collect(),
        )
        .unwrap();
        assert_eq!(variables["adjustedCPU"], Some(Value::Int(3850)));
        assert_eq!(variables["cpuLevel"], Some(Value::Int(4)));
    }

    #[test]
    fn expressions_compare_numbers_and_match_wildcards() {
        let value = |text| evaluate(text, &Variables::new()).unwrap();
        assert_eq!(value("(round(2.5 * 1))"), Some(Value::Int(3)));
        assert_eq!(value("((7)-(9))"), Some(Value::Int(-2)));
        assert_eq!(
            value("not (1 >= 2) and 0x10 == 16"),
            Some(Value::Bool(true))
        );
        assert_eq!(
            value(r#"match("Radeon 9600", "*9??*")"#),
            Some(Value::Bool(true))
        );
        assert_eq!(
            value(r#"match("Radeon 960", "*9??0*")"#),
            Some(Value::Bool(false))
        );
        assert_eq!(value("$missing or true"), Some(Value::Bool(true)));
        assert_eq!(value("$missing and true"), None);
        let locale = [("locale".to_owned(), Some(Value::Text("en-us".into())))]
            .into_iter()
            .collect();
        let matched = evaluate(r#"match(${locale}, "en-us")"#, &locale).unwrap();
        assert_eq!(matched, Some(Value::Bool(true)));
        assert!(run("if (1)\n", Variables::new()).is_err());
        assert!(evaluate("nosuch(1)", &Variables::new()).is_err());
    }
}
