//! Resilient config loading: one bad value must never cost the user the whole file.
//!
//! [`SalvageLoad::load_from`] reads raw bytes, tries a clean whole-struct parse and, only when that
//! fails, backs the ORIGINAL bytes up to `<file>.bad` (or `.bad.1` .. `.bad.8` when earlier
//! generations hold different content) BEFORE anything can save over them, then rebuilds field by
//! field with [`salvage_field`] / [`salvage_vec`] / [`salvage_map`] so one corrupt entry drops only
//! itself. Loading never errors: a missing file yields [`SalvageLoad::fallback`].

use serde::de::DeserializeOwned;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// Number of generational backup slots (`.bad`, `.bad.1` .. `.bad.8`).
const BAD_SLOTS: usize = 9;

/// A TOML-backed config whose load recovers field-by-field instead of resetting the whole file.
pub trait SalvageLoad: Sized + Default + DeserializeOwned {
    /// File name used verbatim in every warning, e.g. `"profile.toml"`.
    const FILE: &'static str;

    /// Used when the file is ABSENT or not even valid TOML. Defaults to [`Default`].
    #[must_use]
    fn fallback() -> Self {
        Self::default()
    }

    /// Rebuild from a structurally valid table, keeping what parses.
    fn salvage(table: &toml::Table) -> Self;

    /// Load from `path`; never errors, never destroys the user bytes.
    #[must_use]
    fn load_from(path: &Path) -> Self {
        let bytes = match std::fs::read(path) {
            Ok(b) => b,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Self::fallback(),
            Err(e) => {
                eprintln!(
                    "neuron2: could not read {} ({e}); using defaults for this run",
                    Self::FILE
                );
                return Self::fallback();
            }
        };
        let raw = match String::from_utf8(bytes) {
            Ok(s) => s,
            Err(e) => {
                backup_degraded(path, e.as_bytes());
                eprintln!(
                    "neuron2: {} is not valid UTF-8; using defaults (original preserved)",
                    Self::FILE
                );
                return Self::fallback();
            }
        };
        if let Ok(cfg) = toml::from_str::<Self>(&raw) {
            return cfg;
        }
        backup_degraded(path, raw.as_bytes());
        match toml::from_str::<toml::Table>(&raw) {
            Ok(table) => {
                eprintln!(
                    "neuron2: {}: some values are malformed; salvaging what parses (original preserved)",
                    Self::FILE
                );
                Self::salvage(&table)
            }
            Err(e) => {
                eprintln!(
                    "neuron2: {} is not valid TOML ({e}); using defaults (original preserved)",
                    Self::FILE
                );
                Self::fallback()
            }
        }
    }
}

/// One field. `None` = key absent OR malformed (malformed warns by name).
#[must_use]
pub fn salvage_field<T: DeserializeOwned>(table: &toml::Table, key: &str, file: &str) -> Option<T> {
    let v = table.get(key)?;
    match v.clone().try_into() {
        Ok(t) => Some(t),
        Err(e) => {
            eprintln!("neuron2: {file}: `{key}` is malformed ({e}); keeping the default");
            None
        }
    }
}

/// A `Vec` field salvaged per element: malformed elements are dropped, good ones kept in order.
#[must_use]
pub fn salvage_vec<T: DeserializeOwned>(
    table: &toml::Table,
    key: &str,
    file: &str,
) -> Option<Vec<T>> {
    let toml::Value::Array(items) = table.get(key)? else {
        eprintln!("neuron2: {file}: `{key}` is not an array; keeping the default");
        return None;
    };
    let mut out = Vec::with_capacity(items.len());
    for (i, item) in items.iter().enumerate() {
        match item.clone().try_into() {
            Ok(t) => out.push(t),
            Err(e) => {
                eprintln!("neuron2: {file}: `{key}`[{i}] is malformed ({e}); dropping that entry");
            }
        }
    }
    Some(out)
}

/// A positional `Vec` (index carries meaning): bad elements become `T::default()` in place.
#[must_use]
pub fn salvage_vec_positional<T: DeserializeOwned + Default>(
    table: &toml::Table,
    key: &str,
    file: &str,
) -> Option<Vec<T>> {
    let toml::Value::Array(items) = table.get(key)? else {
        eprintln!("neuron2: {file}: `{key}` is not an array; keeping the default");
        return None;
    };
    let mut out = Vec::with_capacity(items.len());
    for (i, item) in items.iter().enumerate() {
        match item.clone().try_into() {
            Ok(t) => out.push(t),
            Err(e) => {
                eprintln!("neuron2: {file}: `{key}`[{i}] is malformed ({e}); resetting that slot");
                out.push(T::default());
            }
        }
    }
    Some(out)
}

/// A map field salvaged per entry: malformed entries are dropped by name.
#[must_use]
pub fn salvage_map<T: DeserializeOwned>(
    table: &toml::Table,
    key: &str,
    file: &str,
) -> Option<BTreeMap<String, T>> {
    let toml::Value::Table(entries) = table.get(key)? else {
        eprintln!("neuron2: {file}: `{key}` is not a table; keeping the default");
        return None;
    };
    let mut out = BTreeMap::new();
    for (name, entry) in entries {
        match entry.clone().try_into() {
            Ok(t) => {
                out.insert(name.clone(), t);
            }
            Err(e) => {
                eprintln!(
                    "neuron2: {file}: `{key}.{name}` is malformed ({e}); dropping that entry"
                );
            }
        }
    }
    Some(out)
}

/// `cfg.toml` -> `cfg.toml.bad` (append, never replace the extension).
#[must_use]
pub fn bad_path(path: &Path, slot: usize) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(".bad");
    if slot > 0 {
        name.push(format!(".{slot}"));
    }
    path.with_file_name(name)
}

/// Preserve `bytes` in the first free backup slot, or do nothing when an identical backup already
/// exists. Never overwrites a slot holding different content. Falls back to the OS temp dir when
/// the sibling cannot be written; failure is reported, never fatal.
pub fn backup_degraded(path: &Path, bytes: &[u8]) {
    for slot in 0..BAD_SLOTS {
        let p = bad_path(path, slot);
        match std::fs::read(&p) {
            Ok(existing) if existing == bytes => return,
            #[allow(clippy::match_same_arms)]
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                if crate::atomic_write(&p, bytes).is_ok() {
                    return;
                }
                break;
            }
            Err(_) => {} // occupied but unreadable: unknown, leave it alone
        }
    }
    let stem = path.file_name().and_then(|n| n.to_str()).unwrap_or("cfg");
    let tmp = std::env::temp_dir().join(format!("neuron2.{stem}.{}.bad", std::process::id()));
    if crate::atomic_write(&tmp, bytes).is_err() {
        eprintln!("neuron2: could not preserve a copy of the damaged {stem}");
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use serde::Deserialize;

    #[derive(Debug, PartialEq, Default, Deserialize)]
    struct Cfg {
        #[serde(default)]
        dpi: Option<u16>,
        #[serde(default)]
        name: String,
        #[serde(default)]
        stages: Vec<u16>,
        #[serde(default)]
        binds: BTreeMap<String, u8>,
    }

    impl SalvageLoad for Cfg {
        const FILE: &'static str = "cfg.toml";
        fn salvage(t: &toml::Table) -> Self {
            Cfg {
                dpi: salvage_field(t, "dpi", Self::FILE),
                name: salvage_field(t, "name", Self::FILE).unwrap_or_default(),
                stages: salvage_vec(t, "stages", Self::FILE).unwrap_or_default(),
                binds: salvage_map(t, "binds", Self::FILE).unwrap_or_default(),
            }
        }
    }

    fn scratch(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("n2-salvage-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn clean_file_loads_without_a_backup() {
        let d = scratch("clean");
        let p = d.join("cfg.toml");
        std::fs::write(&p, "dpi = 800\nname = \"a\"\nstages = [400, 800]\n").unwrap();
        let c = Cfg::load_from(&p);
        assert_eq!(
            (c.dpi, c.name.as_str(), c.stages.as_slice()),
            (Some(800), "a", &[400, 800][..])
        );
        assert!(!bad_path(&p, 0).exists());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn missing_file_is_the_fallback() {
        let d = scratch("missing");
        assert_eq!(Cfg::load_from(&d.join("none.toml")), Cfg::default());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn one_bad_value_costs_only_itself_and_the_original_is_kept() {
        let d = scratch("partial");
        let p = d.join("cfg.toml");
        let raw = "dpi = \"loud\"\nname = \"keep\"\nstages = [400, \"x\", 1600]\n[binds]\na = 1\nb = \"bad\"\n";
        std::fs::write(&p, raw).unwrap();
        let c = Cfg::load_from(&p);
        assert_eq!(c.dpi, None);
        assert_eq!(c.name, "keep");
        assert_eq!(c.stages, vec![400, 1600]);
        assert_eq!(c.binds, BTreeMap::from([("a".to_string(), 1u8)]));
        assert_eq!(std::fs::read_to_string(bad_path(&p, 0)).unwrap(), raw);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn invalid_toml_and_invalid_utf8_fall_back_but_preserve_bytes() {
        let d = scratch("broken");
        let p = d.join("cfg.toml");
        std::fs::write(&p, "this is = = not toml").unwrap();
        assert_eq!(Cfg::load_from(&p), Cfg::default());
        assert_eq!(
            std::fs::read(bad_path(&p, 0)).unwrap(),
            b"this is = = not toml"
        );
        std::fs::write(&p, [0xff, 0xfe, 0x00, 0x41]).unwrap();
        assert_eq!(Cfg::load_from(&p), Cfg::default());
        assert_eq!(
            std::fs::read(bad_path(&p, 1)).unwrap(),
            [0xff, 0xfe, 0x00, 0x41]
        );
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn identical_damage_is_not_backed_up_twice_and_slots_never_overwrite() {
        let d = scratch("slots");
        let p = d.join("cfg.toml");
        for _ in 0..3 {
            std::fs::write(&p, "dpi = \"x\"").unwrap();
            let _ = Cfg::load_from(&p);
        }
        assert!(bad_path(&p, 0).exists() && !bad_path(&p, 1).exists());
        std::fs::write(&p, "dpi = \"y\"").unwrap();
        let _ = Cfg::load_from(&p);
        assert_eq!(
            std::fs::read_to_string(bad_path(&p, 0)).unwrap(),
            "dpi = \"x\""
        );
        assert_eq!(
            std::fs::read_to_string(bad_path(&p, 1)).unwrap(),
            "dpi = \"y\""
        );
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn positional_vec_keeps_indices() {
        let t: toml::Table = toml::from_str("v = [1, \"x\", 3]").unwrap();
        assert_eq!(
            salvage_vec_positional::<u8>(&t, "v", "f"),
            Some(vec![1, 0, 3])
        );
        assert_eq!(salvage_vec_positional::<u8>(&t, "absent", "f"), None);
        let t: toml::Table = toml::from_str("v = 5").unwrap();
        assert_eq!(salvage_vec::<u8>(&t, "v", "f"), None, "not an array");
    }
}
