use crate::Profile;
use crate::migrate::{self, Loaded};
use crate::profile::{name_conflict, sanitize};
use anyhow::{Context, Result, bail};
use n2_data::{ErrorKind, Subject};
use std::path::{Path, PathBuf};

/// A directory of profiles (`<name>.toml`). [`ProfileStore::default_dir`] is the run root's
/// `profiles/`; tests and tools can point it anywhere.
pub struct ProfileStore {
    dir: PathBuf,
}

/// One row of [`ProfileStore::entries`]: a profile that loaded, or the name and reason one did not.
pub enum ProfileEntry {
    Ok(Box<Loaded>),
    Broken { name: String, why: String },
}

impl ProfileStore {
    #[must_use]
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        ProfileStore { dir: dir.into() }
    }

    /// `<run root>/profiles`.
    #[must_use]
    pub fn default_dir() -> Self {
        Self::new(n2_fs::paths::profiles_dir())
    }

    #[must_use]
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// The file a name maps to (the sanitised, case-folded-on-compare stem).
    #[must_use]
    pub fn path(&self, name: &str) -> PathBuf {
        self.dir.join(format!("{}.toml", sanitize(name)))
    }

    /// The identity two display names collide on: sanitised stem, lower-cased. `"My Game"` and
    /// `"my_game"` are the same profile.
    #[must_use]
    pub fn file_key(name: &str) -> String {
        sanitize(name).to_lowercase()
    }

    #[must_use]
    pub fn exists(&self, name: &str) -> bool {
        self.find(name).is_some()
    }

    /// The existing file for `name`, matching case-insensitively on the file key.
    fn find(&self, name: &str) -> Option<PathBuf> {
        let key = Self::file_key(name);
        self.list()
            .into_iter()
            .find(|n| Self::file_key(n) == key)
            .map(|n| self.path(&n))
    }

    /// Save, replacing a profile that files under the same key. Refuses unusable names.
    pub fn save(&self, profile: &Profile) -> Result<PathBuf> {
        if let Some(why) = name_conflict(&profile.name) {
            bail!(
                ErrorKind::BadInput(Subject::Profile)
                    .error(format!("cannot save profile '{}': {why}", profile.name))
            );
        }
        let text = migrate::render(profile)?;
        std::fs::create_dir_all(&self.dir)
            .with_context(|| format!("creating {}", self.dir.display()))?;
        let path = self
            .find(&profile.name)
            .unwrap_or_else(|| self.path(&profile.name));
        n2_fs::atomic_write(&path, text.as_bytes())
            .with_context(|| format!("writing {}", path.display()))?;
        Ok(path)
    }

    /// Load by name. Text that is not TOML is copied to `<file>.bad` and reported as an error;
    /// anything salvageable loads with warnings (see [`crate::migrate`]). A leftover
    /// `<name>.rules.toml` from the original neuron adds a warning: its triggers are ignored.
    pub fn load(&self, name: &str) -> Result<Loaded> {
        let Some(path) = self.find(name) else {
            bail!(ErrorKind::NotFound(Subject::Profile).error(format!(
                "no profile named '{name}' in {}",
                self.dir.display()
            )));
        };
        let bytes = std::fs::read(&path).with_context(|| format!("reading {}", path.display()))?;
        let stem = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or(name)
            .to_string();
        let parsed = match std::str::from_utf8(&bytes).ok() {
            Some(t) => migrate::parse(t, &stem),
            None => Err(anyhow::anyhow!("profile is not valid UTF-8")),
        };
        let mut loaded = match parsed {
            Ok(l) => l,
            Err(e) => {
                n2_fs::salvage::backup_degraded(&path, &bytes);
                return Err(e.context(format!("{} (original kept as .bad)", path.display())));
            }
        };
        let sidecar = path.with_extension("rules.toml");
        if sidecar.exists() {
            loaded.warnings.push(format!(
                "{} holds triggers/rules from the original neuron; neuron2 ignores it",
                sidecar.display()
            ));
        }
        Ok(loaded)
    }

    /// Names of saved profiles, sorted. Sidecars (`x.rules.toml`) are not profiles.
    #[must_use]
    pub fn list(&self) -> Vec<String> {
        let Ok(rd) = std::fs::read_dir(&self.dir) else {
            return Vec::new();
        };
        let mut out: Vec<String> = rd
            .filter_map(Result::ok)
            .map(|e| e.path())
            .filter(|p| p.extension().and_then(|x| x.to_str()) == Some("toml"))
            .filter_map(|p| p.file_stem().and_then(|s| s.to_str()).map(str::to_string))
            .filter(|stem| !stem.contains('.'))
            .collect();
        out.sort();
        out
    }

    /// Every profile, with unreadable ones reported instead of hidden.
    #[must_use]
    pub fn entries(&self) -> Vec<ProfileEntry> {
        self.list()
            .into_iter()
            .map(|n| match self.load(&n) {
                Ok(l) => ProfileEntry::Ok(Box::new(l)),
                Err(e) => ProfileEntry::Broken {
                    name: n,
                    why: format!("{e:#}"),
                },
            })
            .collect()
    }

    /// Delete a profile's file (a legacy `.rules.toml` sidecar is left alone). Clears the active
    /// cursor when it pointed here.
    pub fn delete(&self, name: &str) -> Result<()> {
        let Some(path) = self.find(name) else {
            bail!(ErrorKind::NotFound(Subject::Profile).error(format!(
                "no profile named '{name}' in {}",
                self.dir.display()
            )));
        };
        std::fs::remove_file(&path).with_context(|| format!("deleting {}", path.display()))?;
        Ok(())
    }
}

/// The remembered "last applied" profile name, in `<run root>/active-profile`.
pub fn active() -> Option<String> {
    let s = std::fs::read_to_string(n2_fs::paths::active_profile_path()).ok()?;
    let s = s.trim();
    (!s.is_empty()).then(|| s.to_string())
}

/// Remember `name` as the last applied profile.
pub fn set_active(name: &str) -> Result<()> {
    let path = n2_fs::paths::active_profile_path();
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    Ok(n2_fs::atomic_write(&path, name.as_bytes())?)
}

impl Profile {
    /// Save into the default store.
    pub fn save(&self) -> Result<PathBuf> {
        ProfileStore::default_dir().save(self)
    }

    /// Load from the default store.
    pub fn load(name: &str) -> Result<Loaded> {
        ProfileStore::default_dir().load(name)
    }

    /// Names in the default store.
    #[must_use]
    pub fn list() -> Vec<String> {
        ProfileStore::default_dir().list()
    }

    /// Delete from the default store, clearing the active cursor if it pointed at this profile.
    pub fn delete(name: &str) -> Result<()> {
        ProfileStore::default_dir().delete(name)?;
        if active().is_some_and(|a| ProfileStore::file_key(&a) == ProfileStore::file_key(name)) {
            let _ = std::fs::remove_file(n2_fs::paths::active_profile_path());
        }
        Ok(())
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::profile::tests::sample;
    use std::sync::Mutex;

    static PIN: Mutex<()> = Mutex::new(());

    struct Tmp(PathBuf);
    impl Tmp {
        fn new(tag: &str) -> Tmp {
            let p = std::env::temp_dir().join(format!("n2-profile-{tag}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&p);
            Tmp(p)
        }
    }
    impl Drop for Tmp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn save_load_list_delete() {
        let t = Tmp::new("sld");
        let s = ProfileStore::new(t.0.join("profiles"));
        assert!(s.list().is_empty());
        s.save(&sample()).unwrap();
        let mut other = sample();
        other.name = "Play time".into();
        s.save(&other).unwrap();
        assert_eq!(s.list(), ["Play_time", "work"]);
        let l = s.load("work").unwrap();
        assert_eq!(l.profile, sample());
        assert!(l.warnings.is_empty());
        s.delete("work").unwrap();
        assert_eq!(s.list(), ["Play_time"]);
        assert!(s.load("work").is_err());
        assert!(s.delete("work").is_err());
    }

    #[test]
    fn names_that_collide_on_the_file_key_overwrite_one_file() {
        let t = Tmp::new("key");
        let s = ProfileStore::new(&t.0);
        let mut p = sample();
        p.name = "My Game".into();
        s.save(&p).unwrap();
        p.name = "my game".into();
        p.dpi = Some(400);
        s.save(&p).unwrap();
        assert_eq!(s.list().len(), 1);
        assert_eq!(s.load("MY GAME").unwrap().profile.dpi, Some(400));
        assert!(s.exists("my_game"));
    }

    #[test]
    fn unusable_names_are_refused_before_touching_disk() {
        let t = Tmp::new("bad");
        let s = ProfileStore::new(t.0.join("p"));
        let mut p = sample();
        p.name = "CON".into();
        assert!(s.save(&p).is_err());
        assert!(!t.0.join("p").exists());
    }

    #[test]
    fn legacy_sidecar_is_not_a_profile_and_warns() {
        let t = Tmp::new("side");
        let s = ProfileStore::new(&t.0);
        s.save(&sample()).unwrap();
        std::fs::write(t.0.join("work.rules.toml"), "[[rule]]\n").unwrap();
        assert_eq!(s.list(), ["work"]);
        let l = s.load("work").unwrap();
        assert_eq!(l.warnings.len(), 1);
        assert!(l.warnings[0].contains("rules.toml"));
        s.delete("work").unwrap();
        assert!(
            t.0.join("work.rules.toml").exists(),
            "sidecar is not ours to delete"
        );
    }

    #[test]
    fn damaged_profile_is_kept_as_bad_and_reported_not_hidden() {
        let t = Tmp::new("dmg");
        let s = ProfileStore::new(&t.0);
        std::fs::create_dir_all(&t.0).unwrap();
        std::fs::write(t.0.join("a.toml"), "name = [").unwrap();
        s.save(&sample()).unwrap();
        assert!(s.load("a").is_err());
        assert!(t.0.join("a.toml.bad").exists());
        let entries = s.entries();
        assert_eq!(entries.len(), 2);
        assert!(matches!(&entries[0], ProfileEntry::Broken { name, .. } if name == "a"));
        assert!(matches!(&entries[1], ProfileEntry::Ok(_)));
    }

    #[test]
    fn default_store_and_active_cursor_follow_the_run_dir() {
        let _g = PIN
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let t = Tmp::new("run");
        let _pin = n2_fs::RunDirPin::to(&t.0);
        sample().save().unwrap();
        assert_eq!(Profile::list(), ["work"]);
        assert!(active().is_none());
        set_active("work").unwrap();
        assert_eq!(active().as_deref(), Some("work"));
        assert_eq!(Profile::load("work").unwrap().profile, sample());
        Profile::delete("work").unwrap();
        assert!(Profile::list().is_empty());
        assert!(
            active().is_none(),
            "deleting the active profile clears the cursor"
        );
    }
}
