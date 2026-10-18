use n2_bindings::BindingSet;
use n2_data::{Capability, DeviceDef};
use n2_lighting::Look;
use serde::{Deserialize, Serialize};

pub const DPI_MIN: u16 = 100;
pub const DPI_MAX: u16 = 45_000;
/// Razer firmware keeps at most five DPI stages.
pub const MAX_DPI_STAGES: usize = 5;
pub const POLLING_RATES: [u32; 7] = [125, 250, 500, 1000, 2000, 4000, 8000];

/// A saved bundle of settings. Every field is optional: a profile only touches what it sets.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Profile {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dpi: Option<u16>,
    /// The full DPI stage list (what you cycle through).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub dpi_stages: Vec<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub polling_hz: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub brightness: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub look: Option<Look>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bindings: Option<BindingSet>,
    /// Flash settings to onboard memory vs. apply to the running session only.
    #[serde(default)]
    pub persist: bool,
}

impl Profile {
    #[must_use]
    pub fn new(name: impl Into<String>) -> Self {
        Profile {
            name: name.into(),
            ..Profile::default()
        }
    }

    /// True if the profile sets nothing (a useful guard before save).
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.dpi.is_none()
            && self.dpi_stages.is_empty()
            && self.polling_hz.is_none()
            && self.brightness.is_none()
            && self.look.is_none()
            && self.bindings.as_ref().is_none_or(BindingSet::is_empty)
    }

    /// Problems that make the profile wrong on ANY device (ranges), one string each.
    #[must_use]
    pub fn range_issues(&self) -> Vec<String> {
        let mut out = Vec::new();
        let dpi_ok = |v: u16| (DPI_MIN..=DPI_MAX).contains(&v);
        if let Some(d) = self.dpi.filter(|d| !dpi_ok(*d)) {
            out.push(format!("dpi {d} must be {DPI_MIN}-{DPI_MAX}"));
        }
        if self.dpi_stages.len() > MAX_DPI_STAGES {
            out.push(format!(
                "dpi_stages has {} entries; the device keeps at most {MAX_DPI_STAGES}",
                self.dpi_stages.len()
            ));
        }
        for d in self.dpi_stages.iter().filter(|d| !dpi_ok(**d)) {
            out.push(format!("dpi stage {d} must be {DPI_MIN}-{DPI_MAX}"));
        }
        if let Some(h) = self.polling_hz.filter(|h| !POLLING_RATES.contains(h)) {
            out.push(format!("polling {h} Hz must be one of {POLLING_RATES:?}"));
        }
        if let Some(b) = self.brightness.filter(|b| *b > 100) {
            out.push(format!("brightness {b} must be 0-100"));
        }
        if let Some(set) = &self.bindings {
            for (b, o) in &set.binds {
                if matches!(o, n2_bindings::Output::Key { usage: 0, .. }) {
                    out.push(format!("button {b}: key usage 0 is not a key"));
                }
            }
        }
        if self
            .look
            .as_ref()
            .is_some_and(|l| l.colour.is_none() && l.keys.is_empty())
        {
            out.push("look sets neither a colour nor any keys".into());
        }
        out
    }

    /// Range issues plus everything `def` cannot do, as `(field, reason)` pairs. The first group
    /// is fatal for [`Profile::apply`]; capability gaps only skip that field.
    #[must_use]
    pub fn device_gaps(&self, def: &DeviceDef) -> Vec<(&'static str, String)> {
        let mut out = Vec::new();
        let no = |cap: Capability| format!("{} has no {}", def.name, cap.label());
        if self.dpi.is_some() && self.dpi_stages.is_empty() && !def.supports(Capability::SetDpi) {
            out.push(("dpi", no(Capability::SetDpi)));
        }
        if !self.dpi_stages.is_empty() && !def.supports(Capability::SetDpiStages) {
            out.push(("dpi_stages", no(Capability::SetDpiStages)));
        }
        if let Some(h) = self.polling_hz {
            let cap = if h > 1000 {
                Capability::SetPolling2
            } else {
                Capability::SetPolling
            };
            if !(def.supports(cap) || h <= 1000 && def.supports(Capability::SetPolling2)) {
                out.push(("polling_hz", no(cap)));
            }
        }
        if self.brightness.is_some() && !def.supports(Capability::SetBrightness) {
            out.push(("brightness", no(Capability::SetBrightness)));
        }
        if self.look.is_some() && !def.supports(Capability::Lighting) {
            out.push(("look", no(Capability::Lighting)));
        }
        if let Some(set) = &self.bindings {
            let issues = set.issues(def);
            if !issues.is_empty() {
                out.push(("bindings", issues.join("; ")));
            }
        }
        out
    }

    /// One-line description of what is set, e.g. `dpi 1600, stages 800/1600, 2 binds`.
    #[must_use]
    pub fn summary(&self) -> String {
        let mut parts = Vec::new();
        if let Some(d) = self.dpi {
            parts.push(format!("dpi {d}"));
        }
        if !self.dpi_stages.is_empty() {
            let s: Vec<String> = self.dpi_stages.iter().map(ToString::to_string).collect();
            parts.push(format!("stages {}", s.join("/")));
        }
        if let Some(h) = self.polling_hz {
            parts.push(format!("polling {h} Hz"));
        }
        if let Some(b) = self.brightness {
            parts.push(format!("brightness {b}%"));
        }
        if let Some(l) = &self.look {
            parts.push(format!("look {}", look_text(l)));
        }
        if let Some(b) = self.bindings.as_ref().filter(|b| !b.is_empty()) {
            parts.push(format!(
                "{} bind{}",
                b.len(),
                if b.len() == 1 { "" } else { "s" }
            ));
        }
        if parts.is_empty() {
            "(sets nothing)".into()
        } else {
            let mut s = parts.join(", ");
            if self.persist {
                s.push_str(" [persist]");
            }
            s
        }
    }
}

pub(crate) fn look_text(l: &Look) -> String {
    match (l.colour, l.keys.len()) {
        (Some(c), 0) => c.to_hex(),
        (Some(c), n) => format!("{} + {n} keys", c.to_hex()),
        (None, n) => format!("{n} keys"),
    }
}

/// File stem a profile name maps to: every character that is not alphanumeric, `-` or `_`
/// becomes `_`.
pub(crate) fn sanitize(name: &str) -> String {
    name.chars()
        .map(|c| {
            if c.is_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect()
}

const WINDOWS_DEVICE_NAMES: &[&str] = &[
    "con", "prn", "aux", "nul", "com1", "com2", "com3", "com4", "com5", "com6", "com7", "com8",
    "com9", "lpt1", "lpt2", "lpt3", "lpt4", "lpt5", "lpt6", "lpt7", "lpt8", "lpt9",
];

/// Why this name cannot be a profile, or `None` if it is fine. One check for every naming entry
/// point.
#[must_use]
pub fn name_conflict(name: &str) -> Option<String> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Some("a profile needs a name".into());
    }
    let stem = sanitize(trimmed).to_lowercase();
    // sanitize maps every other character to '_', so "***" becomes "___": require a real one.
    if !stem.chars().any(char::is_alphanumeric) {
        return Some("that name has no letters or digits to file it under".into());
    }
    if WINDOWS_DEVICE_NAMES.contains(&stem.as_str()) {
        return Some(format!("windows won't let a file be called '{trimmed}'"));
    }
    if stem.len() > 120 {
        return Some("that name is too long to file".into());
    }
    None
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
pub(crate) mod tests {
    use super::*;
    use n2_bindings::{Button, Output};
    use n2_data::{
        ButtonSpec, CommandSpec, ControlInterface, Custody, DefOrigin, LightingDef,
        LightingProtocol, Mode, Rgb,
    };
    use std::collections::BTreeMap;

    pub fn full_def() -> DeviceDef {
        let cmd = |class, id| CommandSpec {
            class,
            id,
            size: 0x0A,
            args: Vec::new(),
            transaction_id: None,
        };
        let names = [
            "set_dpi",
            "set_dpi_stages",
            "set_polling",
            "set_polling2",
            "set_brightness",
            "set_button_function",
            "button_function",
        ];
        DeviceDef {
            name: "Test Mouse".into(),
            codename: "t".into(),
            origin: DefOrigin::Builtin,
            vendor_id: 0x1532,
            transaction_id: 0x1f,
            stream_wait_us: 0,
            modes: vec![Mode {
                name: "wired".into(),
                product_id: 0xa7,
            }],
            event_alias_pids: Vec::new(),
            control_interface: ControlInterface {
                usage_page: 1,
                usage: 2,
                feature_report_len: 91,
            },
            commands: names
                .iter()
                .enumerate()
                .map(|(i, n)| ((*n).to_string(), cmd(4, i as u8)))
                .collect(),
            lighting: Some(LightingDef {
                protocol: LightingProtocol::Matrix,
                rows: 1,
                cols: 1,
                varstore: 0,
                led_id: 0,
                effects: BTreeMap::new(),
                custom_id: 5,
                effect: cmd(0x0f, 2),
                custom_frame: None,
                brightness: None,
            }),
            side_plates: None,
            buttons: vec![
                ButtonSpec {
                    id: 5,
                    stock_usage: 0x1e,
                },
                ButtonSpec {
                    id: 6,
                    stock_usage: 0x1f,
                },
            ],
            custody: Custody::Firmware,
        }
    }

    pub fn sample() -> Profile {
        let mut b = BindingSet::new();
        b.bind(Button(5), "ctrl+s".parse::<Output>().unwrap());
        Profile {
            name: "work".into(),
            dpi: Some(1600),
            dpi_stages: vec![800, 1600],
            polling_hz: Some(1000),
            brightness: Some(40),
            look: Some(Look {
                name: "red".into(),
                colour: Some(Rgb::new(255, 0, 0)),
                keys: BTreeMap::new(),
            }),
            bindings: Some(b),
            persist: true,
        }
    }

    #[test]
    fn toml_round_trips_a_full_profile() {
        let p = sample();
        let text = toml::to_string_pretty(&p).unwrap();
        assert_eq!(toml::from_str::<Profile>(&text).unwrap(), p, "{text}");
    }

    #[test]
    fn per_key_look_survives_toml() {
        let mut p = sample();
        p.look.as_mut().unwrap().keys.insert(12, Rgb::new(1, 2, 3));
        let text = toml::to_string_pretty(&p).unwrap();
        assert_eq!(toml::from_str::<Profile>(&text).unwrap(), p, "{text}");
    }

    #[test]
    fn empty_and_summary() {
        assert!(Profile::new("x").is_empty());
        assert_eq!(Profile::new("x").summary(), "(sets nothing)");
        let mut p = Profile::new("x");
        p.bindings = Some(BindingSet::new());
        assert!(p.is_empty());
        assert_eq!(
            sample().summary(),
            "dpi 1600, stages 800/1600, polling 1000 Hz, brightness 40%, look #ff0000, 1 bind [persist]"
        );
    }

    #[test]
    fn ranges_are_checked() {
        assert!(sample().range_issues().is_empty());
        let mut p = Profile::new("x");
        p.dpi = Some(50);
        p.dpi_stages = vec![800; 6];
        p.dpi_stages.push(50_000);
        p.polling_hz = Some(333);
        p.brightness = Some(101);
        assert_eq!(p.range_issues().len(), 5, "{:?}", p.range_issues());
    }

    #[test]
    fn device_gaps_skip_what_the_device_lacks() {
        let p = sample();
        assert!(p.device_gaps(&full_def()).is_empty());
        let mut d = full_def();
        d.commands.clear();
        d.lighting = None;
        let gaps: Vec<&str> = p.device_gaps(&d).iter().map(|g| g.0).collect();
        assert_eq!(
            gaps,
            ["dpi_stages", "polling_hz", "brightness", "look", "bindings"]
        );
    }

    #[test]
    fn hi_res_polling_needs_polling2() {
        let mut p = Profile::new("x");
        p.polling_hz = Some(4000);
        let mut d = full_def();
        assert!(p.device_gaps(&d).is_empty());
        d.commands.remove("set_polling2");
        assert_eq!(p.device_gaps(&d).len(), 1);
    }

    #[test]
    fn bad_button_is_a_device_gap_not_a_range_issue() {
        let mut p = Profile::new("x");
        let mut b = BindingSet::new();
        b.bind(Button(99), "a".parse().unwrap());
        p.bindings = Some(b);
        assert!(p.range_issues().is_empty());
        assert_eq!(p.device_gaps(&full_def())[0].0, "bindings");
    }

    #[test]
    fn names() {
        assert!(name_conflict("work").is_none());
        assert!(name_conflict("  ").is_some());
        assert!(name_conflict("***").is_some());
        assert!(name_conflict("CON").is_some());
        assert!(name_conflict(&"a".repeat(121)).is_some());
        assert_eq!(sanitize("my game/2"), "my_game_2");
    }
}
