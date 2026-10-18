//! Text specs and the catalogue: how the command line names colours, pids, buttons and bind
//! outputs, and the listing of everything nameable (`neuron2 catalogue`).
//!
//! The key grammar and the output vocabulary belong to `n2_settings::bindings`; this module only adds the
//! optional `key:` prefix and the colour names.

use crate::out::Out;
use crate::table::Table;
use anyhow::{Context, Result, bail};
use n2_data::{ErrorKind, Rgb, Subject};
use n2_settings::bindings::key;
use n2_settings::{Button, DpiStep, MouseButton, Output};

/// A device pid typed as hex, with or without `0x`.
pub fn parse_pid(s: &str) -> Result<u16> {
    let t = s.trim();
    let t = t
        .strip_prefix("0x")
        .or_else(|| t.strip_prefix("0X"))
        .unwrap_or(t);
    match u16::from_str_radix(t, 16) {
        Ok(v) => Ok(v),
        Err(_) => bail!("'{s}' is not a device pid; use hex, like 00a8 (see bare `neuron2`)"),
    }
}

/// An on-device button id: decimal (`5`), or hex with a `0x` prefix (`0x4b`).
pub fn parse_button(s: &str) -> Result<Button> {
    s.parse::<Button>()
}

const COLOUR_NAMES: &[(&str, Rgb)] = &[
    ("off", Rgb::BLACK),
    ("black", Rgb::BLACK),
    ("white", Rgb::WHITE),
    ("red", Rgb::new(255, 0, 0)),
    ("green", Rgb::new(0, 255, 0)),
    ("blue", Rgb::new(0, 0, 255)),
    ("yellow", Rgb::new(255, 255, 0)),
    ("cyan", Rgb::new(0, 255, 255)),
    ("magenta", Rgb::new(255, 0, 255)),
    ("orange", Rgb::new(255, 128, 0)),
    ("purple", Rgb::new(128, 0, 255)),
    ("pink", Rgb::new(255, 105, 180)),
];

/// A colour: `#rrggbb`, `rrggbb`, `#rgb`, or a name from the catalogue.
pub fn parse_colour(s: &str) -> Result<Rgb> {
    let t = s.trim();
    if let Some((_, c)) = COLOUR_NAMES.iter().find(|(n, _)| n.eq_ignore_ascii_case(t)) {
        return Ok(*c);
    }
    match Rgb::from_hex(t) {
        Some(c) => Ok(c),
        None => bail!(ErrorKind::BadInput(Subject::Colour).error(format!("'{s}' is not a colour; use hex like ff8000 or #f80, or a name (see `neuron2 catalogue colours`)"))),
    }
}

/// A bind output: `ctrl+s`, `key:ctrl+s`, `mouse:back`, `dpi:cycle`.
pub fn parse_output(s: &str) -> Result<Output> {
    let t = s.trim();
    let body = match t.get(..4) {
        Some(p) if p.eq_ignore_ascii_case("key:") => &t[4..],
        _ => t,
    };
    // A kinded context: the output kind wins over the inner key/mouse/dpi parse error's kind,
    // and `{:#}` reads "'s' is not a bind output: <why>" as before.
    body.parse::<Output>().with_context(|| {
        ErrorKind::BadInput(Subject::Output).error(format!("'{s}' is not a bind output"))
    })
}

/// The spec string that parses back to `o`, always with its kind: `key:ctrl+s`.
#[must_use]
pub fn describe_output(o: Output) -> String {
    match o {
        Output::Key { .. } => format!("key:{o}"),
        _ => o.to_string(),
    }
}

/// A key as printed in listings (`g`, `f13`, or `0xNN` when unnamed).
#[must_use]
pub fn key_name(usage: u8) -> String {
    key::name_for(usage).unwrap_or_else(|| format!("0x{usage:02x}"))
}

// ── catalogue ─────────────────────────────────────────────────────────────────────────────

/// What `neuron2 catalogue [topic]` can list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Topic {
    Keys,
    Modifiers,
    Mouse,
    Dpi,
    Colours,
}

impl Topic {
    /// The topic called `s`.
    #[must_use]
    pub fn parse(s: &str) -> Option<Topic> {
        Topic::ALL.into_iter().find(|t| t.name() == s)
    }

    /// Every topic name.
    #[must_use]
    pub fn names() -> Vec<&'static str> {
        Topic::ALL.iter().map(|t| t.name()).collect()
    }

    const ALL: [Topic; 5] = [
        Topic::Keys,
        Topic::Modifiers,
        Topic::Mouse,
        Topic::Dpi,
        Topic::Colours,
    ];

    fn name(self) -> &'static str {
        match self {
            Topic::Keys => "keys",
            Topic::Modifiers => "modifiers",
            Topic::Mouse => "mouse",
            Topic::Dpi => "dpi",
            Topic::Colours => "colours",
        }
    }

    fn entries(self) -> Vec<(String, String)> {
        match self {
            Topic::Keys => (0u8..=255)
                .filter(|u| !(0xE0..=0xE7).contains(u))
                .filter_map(|u| key::name_for(u).map(|n| (n, format!("0x{u:02x}"))))
                .collect(),
            Topic::Modifiers => (0xE0u8..=0xE7)
                .filter_map(|u| key::name_for(u).map(|n| (n, format!("0x{u:02x}"))))
                .collect(),
            Topic::Mouse => MouseButton::ALL
                .iter()
                .map(|b| (b.name().to_string(), format!("mouse:{}", b.name())))
                .collect(),
            Topic::Dpi => DpiStep::ALL
                .iter()
                .map(|s| (s.name().to_string(), format!("dpi:{}", s.name())))
                .collect(),
            Topic::Colours => COLOUR_NAMES
                .iter()
                .map(|(n, c)| ((*n).to_string(), c.to_hex()))
                .collect(),
        }
    }
}

/// The catalogue: every nameable thing, or one topic, one table each.
#[must_use]
pub fn catalogue(topic: Option<Topic>) -> Out {
    let one;
    let topics: &[Topic] = match topic {
        Some(t) => {
            one = [t];
            &one
        }
        None => &Topic::ALL,
    };
    let mut out = Out::new();
    for &t in topics {
        let mut table = Table::new(&["NAME", "VALUE"]).title(t.name());
        for (n, v) in t.entries() {
            table.push([n, v]);
        }
        out.push(table);
    }
    if topic.is_none() {
        let mut forms = Table::new(&["FORM", "MEANS"]).title("forms");
        forms.push(["ctrl+s", "a key chord (same as key:ctrl+s)"]);
        forms.push(["key:ctrl+s", "a key chord"]);
        forms.push(["mouse:back", "a mouse button (not hardware-verified yet)"]);
        forms.push(["dpi:cycle", "a DPI step (not hardware-verified yet)"]);
        out.push(forms);
    }
    out
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn outputs_round_trip_through_the_description() {
        for spec in [
            "key:ctrl+s",
            "key:f13",
            "mouse:back",
            "mouse:forward",
            "dpi:cycle",
            "dpi:up",
            "key:a",
        ] {
            let o = parse_output(spec).unwrap();
            assert_eq!(describe_output(o), spec);
        }
        assert_eq!(
            parse_output("ctrl+s").unwrap(),
            Output::Key {
                mods: 1,
                usage: 0x16
            }
        );
        assert_eq!(
            parse_output("KEY:Alt+F4").unwrap(),
            Output::Key {
                mods: 4,
                usage: 0x3d
            }
        );
        let e = parse_output("mouse:thumb").unwrap_err().to_string();
        assert!(
            e.contains("not a bind output") && e.contains("thumb"),
            "{e}"
        );
        assert!(parse_output("dpi:sideways").is_err());
        assert!(parse_output("").is_err());
        assert!(
            parse_output("é").is_err(),
            "non-ascii must not slice a char boundary"
        );
    }

    #[test]
    fn pids_buttons_and_colours() {
        assert_eq!(parse_pid("00a8").unwrap(), 0xa8);
        assert_eq!(parse_pid("0xA8").unwrap(), 0xa8);
        assert!(parse_pid("zz").is_err());
        assert_eq!(parse_button("5").unwrap(), Button(5));
        assert_eq!(parse_button("0x4b").unwrap(), Button(0x4b));
        assert!(parse_button("300").is_err());
        assert_eq!(parse_colour("#f80").unwrap(), Rgb::new(255, 136, 0));
        assert_eq!(parse_colour("Red").unwrap(), Rgb::new(255, 0, 0));
        assert!(
            parse_colour("bluish")
                .unwrap_err()
                .to_string()
                .contains("not a colour")
        );
    }

    #[test]
    fn key_names_fall_back_to_hex() {
        assert_eq!(key_name(0x0a), "g");
        assert_eq!(key_name(0x01), "0x01");
    }

    #[test]
    fn catalogue_lists_every_topic_or_one() {
        let all = catalogue(None);
        let text = all.ascii();
        for t in ["keys", "modifiers", "mouse", "dpi", "colours", "forms"] {
            assert!(text.contains(&format!("| {t} ")), "{t}");
        }
        assert_eq!(all.tables.len(), 6);
        assert!(Topic::Keys.entries().len() > 80);
        assert_eq!(Topic::Modifiers.entries().len(), 8);
        let one = catalogue(Some(Topic::Mouse));
        assert_eq!(one.tables.len(), 1);
        let s = one.ascii();
        assert!(crate::testing::has_row(&s, &["back", "mouse:back"]), "{s}");
        assert!(!s.contains("modifiers"));
    }
}
