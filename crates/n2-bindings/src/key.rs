//! Key names and HID keyboard usages (usage page 0x07) for onboard key bindings.

use anyhow::{Result, bail};
use n2_data::{ErrorKind, Subject};

/// Non-letter, non-digit, non-function keys: `(name, usage)`.
const NAMED: &[(&str, u8)] = &[
    ("enter", 0x28),
    ("esc", 0x29),
    ("backspace", 0x2A),
    ("tab", 0x2B),
    ("space", 0x2C),
    ("minus", 0x2D),
    ("equals", 0x2E),
    ("lbracket", 0x2F),
    ("rbracket", 0x30),
    ("backslash", 0x31),
    ("semicolon", 0x33),
    ("quote", 0x34),
    ("grave", 0x35),
    ("comma", 0x36),
    ("period", 0x37),
    ("slash", 0x38),
    ("capslock", 0x39),
    ("printscreen", 0x46),
    ("scrolllock", 0x47),
    ("pause", 0x48),
    ("insert", 0x49),
    ("home", 0x4A),
    ("pageup", 0x4B),
    ("delete", 0x4C),
    ("end", 0x4D),
    ("pagedown", 0x4E),
    ("right", 0x4F),
    ("left", 0x50),
    ("down", 0x51),
    ("up", 0x52),
    ("numlock", 0x53),
];

/// Accepted alternative spellings.
const ALIASES: &[(&str, &str)] = &[
    ("return", "enter"),
    ("escape", "esc"),
    ("del", "delete"),
    ("ins", "insert"),
    ("pgup", "pageup"),
    ("pgdn", "pagedown"),
    ("prtsc", "printscreen"),
    ("control", "ctrl"),
    ("super", "win"),
    ("gui", "win"),
    ("meta", "win"),
    ("cmd", "win"),
    ("lctrl", "ctrl"),
    ("lshift", "shift"),
    ("lalt", "alt"),
    ("lwin", "win"),
];

/// Modifier names in bit order (bit 0 = left ctrl .. bit 7 = right GUI); usage is `0xE0 + bit`.
const MODIFIERS: [&str; 8] = [
    "ctrl", "shift", "alt", "win", "rctrl", "rshift", "ralt", "rwin",
];

fn canonical(name: &str) -> String {
    let lower = name.trim().to_ascii_lowercase();
    ALIASES
        .iter()
        .find(|(a, _)| *a == lower)
        .map_or(lower, |(_, c)| (*c).to_string())
}

fn modifier_bit(name: &str) -> Option<u8> {
    MODIFIERS.iter().position(|m| *m == name).map(|i| 1u8 << i)
}

/// HID usage for a single key name (`a`, `7`, `f5`, `enter`, a modifier name, or `0x..` hex).
#[must_use]
pub fn usage_for(name: &str) -> Option<u8> {
    let n = canonical(name);
    if let Some(i) = MODIFIERS.iter().position(|m| *m == n) {
        return Some(0xE0 + i as u8);
    }
    if let Some(&(_, u)) = NAMED.iter().find(|(k, _)| *k == n) {
        return Some(u);
    }
    if let Some(hex) = n.strip_prefix("0x") {
        return u8::from_str_radix(hex, 16).ok().filter(|u| *u != 0);
    }
    match n.as_bytes() {
        [c @ b'a'..=b'z'] => Some(0x04 + (c - b'a')),
        [c @ b'1'..=b'9'] => Some(0x1E + (c - b'1')),
        [b'0'] => Some(0x27),
        [b'f', ..] => match n[1..].parse::<u8>() {
            Ok(k @ 1..=12) => Some(0x3A + (k - 1)),
            Ok(k @ 13..=24) => Some(0x68 + (k - 13)),
            _ => None,
        },
        _ => None,
    }
}

/// The printed name for a usage, if it has one.
#[must_use]
pub fn name_for(usage: u8) -> Option<String> {
    Some(match usage {
        0x04..=0x1D => char::from(b'a' + (usage - 0x04)).to_string(),
        0x1E..=0x26 => char::from(b'1' + (usage - 0x1E)).to_string(),
        0x27 => "0".into(),
        0x3A..=0x45 => format!("f{}", usage - 0x3A + 1),
        0x68..=0x73 => format!("f{}", usage - 0x68 + 13),
        0xE0..=0xE7 => MODIFIERS[usize::from(usage - 0xE0)].to_string(),
        _ => NAMED.iter().find(|(_, u)| *u == usage)?.0.to_string(),
    })
}

/// `"ctrl+shift+s"` -> `(mods, usage)`. Every part but the last must be a modifier; the last is
/// the key (a modifier alone is allowed: `shift`).
pub fn parse_key(text: &str) -> Result<(u8, u8)> {
    let mut parts: Vec<&str> = text.split('+').map(str::trim).collect();
    let Some(main) = parts.pop().filter(|p| !p.is_empty()) else {
        bail!(ErrorKind::BadInput(Subject::Key).error("empty key"));
    };
    let Some(usage) = usage_for(main) else {
        bail!(ErrorKind::BadInput(Subject::Key).error(format!("unknown key '{main}'")));
    };
    let mut mods = 0u8;
    for p in parts {
        match modifier_bit(&canonical(p)) {
            Some(bit) => mods |= bit,
            None => {
                bail!(ErrorKind::BadInput(Subject::Key).error(format!(
                    "'{p}' is not a modifier (ctrl, shift, alt, win, rctrl, rshift, ralt, rwin)"
                )))
            }
        }
    }
    Ok((mods, usage))
}

/// `(mods, usage)` -> `"ctrl+shift+s"`; an unnamed usage prints as `0xNN`.
#[must_use]
pub fn format_key(mods: u8, usage: u8) -> String {
    let mut out = String::new();
    for (i, m) in MODIFIERS.iter().enumerate() {
        if mods & (1 << i) != 0 {
            out.push_str(m);
            out.push('+');
        }
    }
    out.push_str(&name_for(usage).unwrap_or_else(|| format!("{usage:#04x}")));
    out
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn letters_digits_function_keys() {
        assert_eq!(usage_for("a"), Some(0x04));
        assert_eq!(usage_for("Z"), Some(0x1D));
        assert_eq!(usage_for("1"), Some(0x1E));
        assert_eq!(usage_for("0"), Some(0x27));
        assert_eq!(usage_for("f1"), Some(0x3A));
        assert_eq!(usage_for("F12"), Some(0x45));
        assert_eq!(usage_for("f13"), Some(0x68));
        assert_eq!(usage_for("f24"), Some(0x73));
        assert_eq!(usage_for("f25"), None);
        assert_eq!(usage_for("f0"), None);
    }

    #[test]
    fn aliases_and_hex() {
        assert_eq!(usage_for("Return"), Some(0x28));
        assert_eq!(usage_for("0x65"), Some(0x65));
        assert_eq!(usage_for("0x00"), None);
        assert_eq!(usage_for("super"), Some(0xE3));
    }

    #[test]
    fn modifier_masks() {
        assert_eq!(parse_key("ctrl+shift+s").unwrap(), (0b11, 0x16));
        assert_eq!(parse_key("rwin+l").unwrap(), (0x80, 0x0F));
        assert_eq!(parse_key("shift").unwrap(), (0, 0xE1));
        assert!(parse_key("a+b").is_err());
        assert!(parse_key("ctrl+").is_err());
        assert!(parse_key("nonsense").is_err());
    }

    #[test]
    fn every_named_usage_round_trips() {
        for u in 0u8..=255 {
            if let Some(n) = name_for(u) {
                assert_eq!(usage_for(&n), Some(u), "{n}");
            }
        }
    }

    #[test]
    fn format_orders_modifiers_by_bit() {
        assert_eq!(format_key(0b101, 0x3D), "ctrl+alt+f4");
        assert_eq!(format_key(0, 0x65), "0x65");
    }
}
