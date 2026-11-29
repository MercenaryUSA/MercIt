//! A deliberately tiny TOML subset: `[section]` headers and `key = value` pairs
//! where value is a basic string, integer, float or boolean. That is all MercIt's
//! configuration needs, and it avoids pulling serde + toml (~15 crates) into a
//! utility whose dependency tree should stay minimal. Malformed lines are
//! reported and skipped, never fatal.

use std::collections::BTreeMap;
use std::fmt::Write;

#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Str(String),
    Int(i64),
    Float(f64),
    Bool(bool),
}

impl Value {
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Value::Str(s) => Some(s),
            _ => None,
        }
    }
    pub fn as_int(&self) -> Option<i64> {
        match self {
            Value::Int(i) => Some(*i),
            Value::Float(f) => Some(*f as i64),
            _ => None,
        }
    }
    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Value::Bool(b) => Some(*b),
            _ => None,
        }
    }
}

/// Parsed table keyed by `"section.key"`.
#[derive(Default, Debug)]
pub struct Table {
    pub values: BTreeMap<String, Value>,
    pub errors: Vec<String>,
}

impl Table {
    pub fn get(&self, key: &str) -> Option<&Value> {
        self.values.get(key)
    }
}

pub fn parse(src: &str) -> Table {
    let mut t = Table::default();
    let mut section = String::new();
    for (n, raw) in src.lines().enumerate() {
        let line = strip_comment(raw).trim();
        if line.is_empty() {
            continue;
        }
        if let Some(rest) = line.strip_prefix('[') {
            match rest.strip_suffix(']') {
                Some(name) => section = name.trim().to_string(),
                None => t.errors.push(format!("line {}: bad section header", n + 1)),
            }
            continue;
        }
        let Some((k, v)) = line.split_once('=') else {
            t.errors
                .push(format!("line {}: expected key = value", n + 1));
            continue;
        };
        let key = k.trim().trim_matches('"');
        match parse_value(v.trim()) {
            Some(val) => {
                let full = if section.is_empty() {
                    key.to_string()
                } else {
                    format!("{section}.{key}")
                };
                t.values.insert(full, val);
            }
            None => t
                .errors
                .push(format!("line {}: invalid value for '{key}'", n + 1)),
        }
    }
    t
}

fn strip_comment(line: &str) -> &str {
    let (mut basic, mut literal) = (false, false);
    let mut chars = line.char_indices();
    while let Some((i, c)) = chars.next() {
        if basic {
            match c {
                '\\' => {
                    chars.next();
                }
                '"' => basic = false,
                _ => {}
            }
        } else if literal {
            literal = c != '\'';
        } else {
            match c {
                '"' => basic = true,
                '\'' => literal = true,
                '#' => return &line[..i],
                _ => {}
            }
        }
    }
    line
}

fn parse_value(v: &str) -> Option<Value> {
    if let Some(body) = v.strip_prefix('"') {
        let body = body.strip_suffix('"')?;
        let mut out = String::new();
        let mut chars = body.chars();
        while let Some(c) = chars.next() {
            if c == '\\' {
                match chars.next()? {
                    'n' => out.push('\n'),
                    't' => out.push('\t'),
                    '\\' => out.push('\\'),
                    '"' => out.push('"'),
                    _ => return None,
                }
            } else if c == '"' {
                return None;
            } else {
                out.push(c);
            }
        }
        return Some(Value::Str(out));
    }
    if let Some(body) = v.strip_prefix('\'') {
        // Literal string: no escapes (handy for Windows paths).
        return Some(Value::Str(body.strip_suffix('\'')?.to_string()));
    }
    match v {
        "true" => return Some(Value::Bool(true)),
        "false" => return Some(Value::Bool(false)),
        _ => {}
    }
    let clean = v.replace('_', "");
    if let Ok(i) = clean.parse::<i64>() {
        return Some(Value::Int(i));
    }
    clean.parse::<f64>().ok().map(Value::Float)
}

pub fn quote(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// Ordered writer that produces readable TOML.
#[derive(Default)]
pub struct Writer {
    out: String,
}

impl Writer {
    pub fn comment(&mut self, text: &str) {
        let _ = writeln!(self.out, "# {text}");
    }
    pub fn section(&mut self, name: &str) {
        if !self.out.is_empty() {
            self.out.push('\n');
        }
        let _ = writeln!(self.out, "[{name}]");
    }
    pub fn str(&mut self, k: &str, v: &str) {
        let _ = writeln!(self.out, "{k} = {}", quote(v));
    }
    pub fn int(&mut self, k: &str, v: i64) {
        let _ = writeln!(self.out, "{k} = {v}");
    }
    pub fn bool(&mut self, k: &str, v: bool) {
        let _ = writeln!(self.out, "{k} = {v}");
    }
    pub fn finish(self) -> String {
        self.out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_sections_and_types() {
        let t = parse(
            "top = 1\n[general]\nname = \"Merc # It\" # comment\nflag = true\n\n[output]\nq = 90\npath = 'C:\\Users\\x'\nf = 1.5\n",
        );
        assert!(t.errors.is_empty(), "{:?}", t.errors);
        assert_eq!(t.get("top"), Some(&Value::Int(1)));
        assert_eq!(t.get("general.name").unwrap().as_str(), Some("Merc # It"));
        assert_eq!(t.get("general.flag").unwrap().as_bool(), Some(true));
        assert_eq!(t.get("output.q").unwrap().as_int(), Some(90));
        assert_eq!(t.get("output.path").unwrap().as_str(), Some("C:\\Users\\x"));
        assert_eq!(t.get("output.f"), Some(&Value::Float(1.5)));
    }

    #[test]
    fn errors_are_collected_not_fatal() {
        let t = parse("[ok]\nbroken line\nx = \"unterminated\nalso = 3\n[bad\n");
        assert_eq!(t.errors.len(), 3, "{:?}", t.errors);
        assert_eq!(t.get("ok.also").unwrap().as_int(), Some(3));
    }

    #[test]
    fn quote_roundtrip() {
        let s = "a \"b\" \\ c\nd";
        let t = parse(&format!("k = {}", quote(s)));
        assert_eq!(t.get("k").unwrap().as_str(), Some(s));
    }

    #[test]
    fn garbage_input_does_not_panic() {
        let junk = "\u{0}\u{FFFD}[[[\n=\n\"\"\"\n= = =\n#\n[a]]\nk = '";
        let _ = parse(junk);
    }
}
