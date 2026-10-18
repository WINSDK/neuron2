//! Reading profile text, including profiles written by the original neuron.
//!
//! Policy: nothing is silently lost and nothing the user wrote is guessed at. A key neuron2 does
//! not model is dropped and named in [`Loaded::warnings`]; triggers, macros, Python and other
//! host-side automation are discarded the same way (the rest of the profile still loads). A known
//! field with a malformed value is dropped with a warning rather than failing the whole file.
//! Only text that is not TOML at all is an error.

use crate::bindings::BindingSet;
use crate::profile::Profile;
use anyhow::{Context, Result};
use serde::de::DeserializeOwned;

/// A parsed profile and everything that was dropped to get it.
pub struct Loaded {
    pub profile: Profile,
    pub warnings: Vec<String>,
}

const KNOWN: &[&str] = &[
    "name",
    "dpi",
    "dpi_stages",
    "polling_hz",
    "brightness",
    "look",
    "bindings",
    "persist",
];

/// Host-side automation keys of the original: out of scope, discarded wholesale.
const AUTOMATION: &[&str] = &[
    "rules",
    "triggers",
    "trigger",
    "macros",
    "macro",
    "python",
    "scripts",
    "gestures",
    "gesture",
    "layers",
    "radial",
    "cast",
    "feel",
    "conditions",
    "apps",
    "app_rules",
    "hook",
    "hooks",
];

/// Original profile fields with no onboard equivalent.
const LEGACY: &[&str] = &[
    "idle_secs",
    "in_game_polling",
    "disable_alt_tab",
    "disable_win",
    "disable_alt_f4",
    "disable_alt_esc",
];

fn take<T: DeserializeOwned>(
    table: &mut toml::Table,
    key: &str,
    warnings: &mut Vec<String>,
) -> Option<T> {
    let v = table.remove(key)?;
    match v.try_into() {
        Ok(t) => Some(t),
        Err(e) => {
            warnings.push(format!("`{key}` is malformed ({e}); ignored"));
            None
        }
    }
}

/// Parse profile text. `fallback_name` names a profile whose text has no `name`.
pub fn parse(text: &str, fallback_name: &str) -> Result<Loaded> {
    let mut table: toml::Table = toml::from_str(text).context("profile is not valid TOML")?;
    let mut warnings = Vec::new();

    let keys: Vec<String> = table.keys().cloned().collect();
    for k in keys {
        if KNOWN.contains(&k.as_str()) {
            continue;
        }
        let msg = if AUTOMATION.contains(&k.as_str()) {
            format!(
                "`{k}`: triggers, macros, Python and other host-side automation are not part of neuron2; discarded"
            )
        } else if k == "lighting" {
            "`lighting`: layered lighting stacks are not supported; set a `look` instead; discarded"
                .to_string()
        } else if LEGACY.contains(&k.as_str()) {
            format!("`{k}`: no onboard equivalent in neuron2; dropped")
        } else {
            format!("unknown key `{k}` dropped")
        };
        warnings.push(msg);
        table.remove(&k);
    }

    let name = take::<String>(&mut table, "name", &mut warnings)
        .filter(|n| !n.trim().is_empty())
        .unwrap_or_else(|| fallback_name.to_string());
    let bindings = table.remove("bindings").map(|v| {
        let (set, w) = BindingSet::from_value_lossy(&v);
        warnings.extend(w);
        set
    });
    let profile = Profile {
        name,
        dpi: take(&mut table, "dpi", &mut warnings),
        dpi_stages: take(&mut table, "dpi_stages", &mut warnings).unwrap_or_default(),
        polling_hz: take(&mut table, "polling_hz", &mut warnings),
        brightness: take(&mut table, "brightness", &mut warnings),
        look: take(&mut table, "look", &mut warnings),
        bindings,
        persist: take(&mut table, "persist", &mut warnings).unwrap_or(false),
    };
    Ok(Loaded { profile, warnings })
}

/// Serialise to the on-disk text.
pub fn render(profile: &Profile) -> Result<String> {
    toml::to_string_pretty(profile).context("serialising profile")
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::profile::model::tests::sample;

    #[test]
    fn render_then_parse_is_lossless_and_silent() {
        let p = sample();
        let l = parse(&render(&p).unwrap(), "x").unwrap();
        assert_eq!(l.profile, p);
        assert!(l.warnings.is_empty(), "{:?}", l.warnings);
    }

    #[test]
    fn old_neuron_profile_drops_what_it_cannot_do_and_says_so() {
        let old = r#"
name = "fps"
dpi = 800
dpi_stages = [800, 1600]
polling_hz = 1000
brightness = 50
persist = true
idle_secs = 300
disable_alt_tab = true
in_game_polling = [1000, 500]
future_thing = 3

[[lighting]]
pattern = "wave"

[[rules]]
trigger = "x"
"#;
        let l = parse(old, "fallback").unwrap();
        assert_eq!(l.profile.name, "fps");
        assert_eq!(l.profile.dpi, Some(800));
        assert_eq!(l.profile.dpi_stages, vec![800, 1600]);
        assert!(l.profile.persist);
        assert!(l.profile.look.is_none() && l.profile.bindings.is_none());
        let w = l.warnings.join("\n");
        for k in [
            "idle_secs",
            "disable_alt_tab",
            "in_game_polling",
            "future_thing",
            "lighting",
            "rules",
        ] {
            assert!(w.contains(&format!("`{k}`")), "no warning for {k}: {w}");
        }
        assert!(w.contains("automation") || w.contains("Python"), "{w}");
        assert_eq!(l.warnings.len(), 6, "{w}");
    }

    #[test]
    fn python_and_trigger_keys_load_with_the_rest_intact() {
        let l = parse(
            "name = \"a\"\nbrightness = 10\n[macros]\nx = 1\n[triggers]\ny = 2\n",
            "f",
        )
        .unwrap();
        assert_eq!(l.profile.brightness, Some(10));
        assert_eq!(l.warnings.len(), 2);
        assert!(l.warnings.iter().all(|w| w.contains("not part of neuron2")));
    }

    #[test]
    fn a_malformed_value_costs_only_itself() {
        let l = parse("name = \"a\"\ndpi = \"fast\"\nbrightness = 20\n", "f").unwrap();
        assert_eq!(l.profile.dpi, None);
        assert_eq!(l.profile.brightness, Some(20));
        assert_eq!(l.warnings.len(), 1);
        assert!(l.warnings[0].contains("dpi"));
    }

    #[test]
    fn missing_name_takes_the_fallback() {
        assert_eq!(
            parse("dpi = 800\n", "from-file").unwrap().profile.name,
            "from-file"
        );
        assert_eq!(
            parse("name = \"  \"\n", "from-file").unwrap().profile.name,
            "from-file"
        );
    }

    #[test]
    fn bad_bindings_entries_are_dropped_individually() {
        let t = "name = \"a\"\n[bindings]\n[[bindings.bind]]\nbutton = 5\nto = \"a\"\n[[bindings.bind]]\nbutton = 6\nto = \"???\"\n";
        let l = parse(t, "f").unwrap();
        assert_eq!(l.profile.bindings.unwrap().len(), 1);
        assert_eq!(l.warnings.len(), 1);
    }

    #[test]
    fn not_toml_is_an_error() {
        assert!(parse("name = [", "f").is_err());
    }
}
