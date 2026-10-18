//! Saved looks on disk: `<run root>/looks/<name>.toml`, one file per look.

use crate::Look;
use anyhow::{Context, Result, bail, ensure};
use n2_data::{ErrorKind, Subject};
use std::path::{Path, PathBuf};

/// Longest accepted look name.
pub const MAX_NAME_LEN: usize = 64;

/// Names that are reserved device files on Windows and unusable as file stems there.
const RESERVED: &[&str] = &[
    "con", "prn", "aux", "nul", "com1", "com2", "com3", "com4", "com5", "com6", "com7", "com8",
    "com9", "lpt1", "lpt2", "lpt3", "lpt4", "lpt5", "lpt6", "lpt7", "lpt8", "lpt9",
];

/// Is `name` a safe file stem: 1..=64 of `[A-Za-z0-9_-]` (no separators, dots or reserved names)?
#[must_use]
pub fn valid_name(name: &str) -> bool {
    (1..=MAX_NAME_LEN).contains(&name.len())
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
        && !RESERVED.contains(&name.to_ascii_lowercase().as_str())
}

fn check_name(name: &str) -> Result<()> {
    ensure!(valid_name(name), ErrorKind::BadInput(Subject::Look).error(format!("'{name}' is not a valid look name (1-{MAX_NAME_LEN} of letters, digits, '-' and '_'; not a reserved device name)")));
    Ok(())
}

/// The directory looks live in.
#[must_use]
pub fn dir() -> PathBuf {
    n2_fs::paths::looks_dir()
}

/// The file a look called `name` is saved to.
pub fn path_for(name: &str) -> Result<PathBuf> {
    check_name(name)?;
    Ok(dir().join(format!("{name}.toml")))
}

/// Save (create or replace) a look atomically. Returns the file written.
pub fn save(look: &Look) -> Result<PathBuf> {
    let path = path_for(&look.name)?;
    ensure!(
        !look.is_empty(),
        "look '{}' sets no colour and no keys; nothing to save",
        look.name
    );
    let text = toml::to_string(look).context("look does not serialize")?;
    let dir = dir();
    n2_fs::paths::ensure_dir(&dir).with_context(|| format!("cannot create {}", dir.display()))?;
    n2_fs::atomic_write(&path, text.as_bytes())
        .with_context(|| format!("cannot write {}", path.display()))?;
    Ok(path)
}

/// Load the look saved as `name`. The file name is authoritative for the look's name.
pub fn load(name: &str) -> Result<Look> {
    let path = path_for(name)?;
    load_file(&path, name)
}

fn load_file(path: &Path, name: &str) -> Result<Look> {
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            bail!(
                ErrorKind::NotFound(Subject::Look).error(format!("no saved look called '{name}'"))
            )
        }
        Err(e) => return Err(e).with_context(|| format!("cannot read {}", path.display())),
    };
    let mut look: Look =
        toml::from_str(&text).with_context(|| format!("{} is not a valid look", path.display()))?;
    look.name = name.to_string();
    Ok(look)
}

/// Names of every saved look, sorted. A missing directory is an empty list.
pub fn list() -> Result<Vec<String>> {
    let rd = match std::fs::read_dir(dir()) {
        Ok(rd) => rd,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e).context("cannot read the looks directory"),
    };
    let mut names: Vec<String> = rd
        .flatten()
        .filter(|e| e.path().is_file())
        .filter_map(|e| {
            let p = e.path();
            let stem = p.file_stem()?.to_str()?.to_string();
            (p.extension()? == "toml" && valid_name(&stem)).then_some(stem)
        })
        .collect();
    names.sort();
    Ok(names)
}

/// Delete a saved look. `Ok(false)` when there was none.
pub fn delete(name: &str) -> Result<bool> {
    let path = path_for(name)?;
    match std::fs::remove_file(&path) {
        Ok(()) => Ok(true),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e).with_context(|| format!("cannot delete {}", path.display())),
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use n2_data::Rgb;
    use n2_data::kind_of;
    use n2_fs::RunDirPin;

    fn scratch(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("n2-lighting-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    #[test]
    fn names_are_safe_file_stems() {
        for ok in ["night", "Night-2", "a_b", "x", &"a".repeat(64)] {
            assert!(valid_name(ok), "{ok}");
        }
        for bad in [
            "",
            "a b",
            "../x",
            "a/b",
            "a\\b",
            "a.b",
            "con",
            "NUL",
            "Com1",
            "\u{e9}",
            &"a".repeat(65),
            "x\0",
        ] {
            assert!(!valid_name(bad), "{bad:?}");
        }
        assert!(path_for("../etc").is_err());
    }

    #[test]
    fn save_load_list_delete_round_trip() {
        let _l = n2_testkit::lock();
        let root = scratch("store");
        let _pin = RunDirPin::to(&root);
        assert_eq!(list().unwrap(), Vec::<String>::new(), "no directory yet");
        let mut look = Look::solid("night", Rgb::new(0, 0, 32));
        look.set_key(7, Rgb::WHITE);
        let path = save(&look).unwrap();
        assert_eq!(path, root.join("looks").join("night.toml"));
        save(&Look::solid("alpha", Rgb::WHITE)).unwrap();
        assert_eq!(list().unwrap(), vec!["alpha", "night"]);
        assert_eq!(load("night").unwrap(), look);
        // replacing keeps one file
        let mut newer = look.clone();
        newer.colour = Some(Rgb::BLACK);
        save(&newer).unwrap();
        assert_eq!(load("night").unwrap().colour, Some(Rgb::BLACK));
        assert_eq!(list().unwrap().len(), 2);
        assert!(delete("night").unwrap());
        assert!(!delete("night").unwrap());
        assert_eq!(list().unwrap(), vec!["alpha"]);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn missing_damaged_and_empty_looks_are_clear_errors() {
        let _l = n2_testkit::lock();
        let root = scratch("errs");
        let _pin = RunDirPin::to(&root);
        assert_eq!(
            kind_of(&load("ghost").unwrap_err()),
            Some(ErrorKind::NotFound(Subject::Look))
        );
        assert!(
            save(&Look::named("empty"))
                .unwrap_err()
                .to_string()
                .contains("nothing to save")
        );
        assert_eq!(
            kind_of(&save(&Look::solid("bad name", Rgb::WHITE)).unwrap_err()),
            Some(ErrorKind::BadInput(Subject::Look))
        );
        std::fs::create_dir_all(root.join("looks")).unwrap();
        std::fs::write(root.join("looks").join("broken.toml"), "colour = [").unwrap();
        std::fs::write(root.join("looks").join("notes.txt"), "x").unwrap();
        std::fs::write(root.join("looks").join("has space.toml"), "name = \"x\"").unwrap();
        assert!(
            load("broken")
                .unwrap_err()
                .to_string()
                .contains("not a valid look")
        );
        assert_eq!(
            list().unwrap(),
            vec!["broken"],
            "only well-named toml files are listed"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_file_name_wins_over_a_stale_name_field() {
        let _l = n2_testkit::lock();
        let root = scratch("rename");
        let _pin = RunDirPin::to(&root);
        std::fs::create_dir_all(root.join("looks")).unwrap();
        std::fs::write(
            root.join("looks").join("copy.toml"),
            "name = \"original\"\ncolour = \"#ffffff\"\n",
        )
        .unwrap();
        assert_eq!(load("copy").unwrap().name, "copy");
        let _ = std::fs::remove_dir_all(&root);
    }
}
