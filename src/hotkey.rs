//! Platform-independent hotkey description, e.g. `Ctrl+Shift+S`.
//! Virtual-key codes follow the Win32 `VK_*` numbering.

use std::fmt;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct HotkeySpec {
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
    pub win: bool,
    pub vk: u32,
}

const NAMED_KEYS: &[(&str, u32)] = &[
    ("PrintScreen", 0x2C),
    ("Space", 0x20),
    ("Insert", 0x2D),
    ("Delete", 0x2E),
    ("Home", 0x24),
    ("End", 0x23),
    ("PageUp", 0x21),
    ("PageDown", 0x22),
    ("Pause", 0x13),
    ("Left", 0x25),
    ("Up", 0x26),
    ("Right", 0x27),
    ("Down", 0x28),
];

const ALIASES: &[(&str, u32)] = &[
    ("PrtSc", 0x2C),
    ("PrtScn", 0x2C),
    ("Del", 0x2E),
    ("Ins", 0x2D),
];

impl HotkeySpec {
    pub fn parse(s: &str) -> Result<Self, String> {
        let mut h = HotkeySpec {
            ctrl: false,
            shift: false,
            alt: false,
            win: false,
            vk: 0,
        };
        for part in s.split('+').map(str::trim) {
            match part.to_ascii_lowercase().as_str() {
                "ctrl" | "control" => h.ctrl = true,
                "shift" => h.shift = true,
                "alt" => h.alt = true,
                "win" | "windows" | "super" => h.win = true,
                "" => return Err(format!("empty key in '{s}'")),
                _ => {
                    if h.vk != 0 {
                        return Err(format!("more than one key in '{s}'"));
                    }
                    h.vk = key_code(part).ok_or_else(|| format!("unknown key '{part}'"))?;
                }
            }
        }
        if h.vk == 0 {
            return Err(format!("no key in '{s}'"));
        }
        Ok(h)
    }
}

fn key_code(name: &str) -> Option<u32> {
    let upper = name.to_ascii_uppercase();
    if upper.len() == 1 {
        let c = upper.as_bytes()[0];
        if c.is_ascii_uppercase() || c.is_ascii_digit() {
            return Some(c as u32);
        }
    }
    if let Some(n) = upper.strip_prefix('F').and_then(|n| n.parse::<u32>().ok()) {
        if (1..=24).contains(&n) {
            return Some(0x70 + n - 1);
        }
    }
    NAMED_KEYS
        .iter()
        .chain(ALIASES)
        .find(|(n, _)| n.eq_ignore_ascii_case(name))
        .map(|(_, vk)| *vk)
}

fn key_name(vk: u32) -> String {
    match vk {
        0x30..=0x39 | 0x41..=0x5A => char::from(vk as u8).to_string(),
        0x70..=0x87 => format!("F{}", vk - 0x70 + 1),
        _ => NAMED_KEYS
            .iter()
            .find(|(_, v)| *v == vk)
            .map(|(n, _)| n.to_string())
            .unwrap_or_else(|| format!("0x{vk:02X}")),
    }
}

impl fmt::Display for HotkeySpec {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.ctrl {
            f.write_str("Ctrl+")?;
        }
        if self.alt {
            f.write_str("Alt+")?;
        }
        if self.shift {
            f.write_str("Shift+")?;
        }
        if self.win {
            f.write_str("Win+")?;
        }
        f.write_str(&key_name(self.vk))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_and_display() {
        let h = HotkeySpec::parse("ctrl + shift + s").unwrap();
        assert!(h.ctrl && h.shift && !h.alt && !h.win);
        assert_eq!(h.vk, 'S' as u32);
        assert_eq!(h.to_string(), "Ctrl+Shift+S");
        assert_eq!(
            HotkeySpec::parse("PrtSc").unwrap().to_string(),
            "PrintScreen"
        );
        assert_eq!(HotkeySpec::parse("Win+F12").unwrap().vk, 0x7B);
    }

    #[test]
    fn rejects_bad_specs() {
        assert!(HotkeySpec::parse("Ctrl+Shift").is_err());
        assert!(HotkeySpec::parse("Ctrl+A+B").is_err());
        assert!(HotkeySpec::parse("Ctrl+Banana").is_err());
        assert!(HotkeySpec::parse("Ctrl++").is_err());
        assert!(HotkeySpec::parse("F25").is_err());
    }

    #[test]
    fn roundtrip_all_named() {
        for (name, _) in NAMED_KEYS {
            let h = HotkeySpec::parse(&format!("Alt+{name}")).unwrap();
            assert_eq!(HotkeySpec::parse(&h.to_string()).unwrap(), h);
        }
    }
}
