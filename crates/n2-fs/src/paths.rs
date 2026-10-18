//! The RUN ROOT: the one directory all neuron2 state lives under, and the layout beneath it.
//!
//! Resolution order for [`run_root`]:
//!   1. an active [`RunDirPin`] (tests, embedding),
//!   2. the `NEURON2_RUN_DIR` environment variable when non-empty,
//!   3. the exe directory when it holds a `portable.flag` marker, or when the exe sits in a
//!      cargo scratch directory (`target/*/deps`, `examples`, ...) so tests never touch real config,
//!   4. the per-user [`data_dir`].
//!
//! The process CWD is never an anchor.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

const PORTABLE_MARKER: &str = "portable.flag";
const APP_DIR: &str = "neuron2";

/// Per-user data directory without the `dirs` crate: `%LOCALAPPDATA%\neuron2` on Windows,
/// `$XDG_DATA_HOME/neuron2` or `~/.local/share/neuron2` elsewhere. `None` when the environment
/// offers no anchor. Not created.
#[must_use]
pub fn data_dir() -> Option<PathBuf> {
    data_dir_from(|k| std::env::var_os(k))
}

/// [`data_dir`] with an injectable environment (testable without mutating process env).
#[must_use]
pub fn data_dir_from(get: impl Fn(&str) -> Option<std::ffi::OsString>) -> Option<PathBuf> {
    let non_empty = |k: &str| get(k).filter(|v| !v.is_empty()).map(PathBuf::from);
    if cfg!(windows) {
        non_empty("LOCALAPPDATA").map(|p| p.join(APP_DIR))
    } else {
        non_empty("XDG_DATA_HOME")
            .filter(|p| p.is_absolute())
            .or_else(|| non_empty("HOME").map(|h| h.join(".local").join("share")))
            .map(|p| p.join(APP_DIR))
    }
}

static PIN: Mutex<Option<PathBuf>> = Mutex::new(None);

/// RAII override of the run root. Restores the previous override on drop. Process-global, so
/// tests that pin must serialize on their own lock.
#[must_use = "the pin is released when dropped"]
pub struct RunDirPin {
    prev: Option<PathBuf>,
}

impl RunDirPin {
    pub fn to(dir: &Path) -> Self {
        let mut slot = PIN.lock().unwrap_or_else(PoisonError::into_inner);
        let prev = slot.replace(dir.to_path_buf());
        RunDirPin { prev }
    }
}

impl Drop for RunDirPin {
    fn drop(&mut self) {
        *PIN.lock().unwrap_or_else(PoisonError::into_inner) = self.prev.take();
    }
}

/// The directory every neuron2 path is resolved against. See the module docs for the order.
#[must_use]
pub fn run_root() -> PathBuf {
    if let Some(p) = PIN.lock().unwrap_or_else(PoisonError::into_inner).clone() {
        return p;
    }
    if let Some(dir) = std::env::var_os("NEURON2_RUN_DIR").filter(|d| !d.is_empty()) {
        return PathBuf::from(dir);
    }
    match std::env::current_exe()
        .ok()
        .and_then(|e| e.parent().map(Path::to_path_buf))
    {
        Some(dir) if is_cargo_scratch(&dir) || dir.join(PORTABLE_MARKER).is_file() => dir,
        exe_dir => data_dir().or(exe_dir).unwrap_or_else(|| PathBuf::from(".")),
    }
}

/// Is `dir` a cargo test/example/build scratch leaf (`deps`, `examples`, `build`, `incremental`)?
fn is_cargo_scratch(dir: &Path) -> bool {
    dir.file_name().is_some_and(|n| {
        matches!(
            n.to_str(),
            Some("deps" | "examples" | "build" | "incremental")
        )
    })
}

/// `<run_root>/profiles`: saved profiles.
#[must_use]
pub fn profiles_dir() -> PathBuf {
    run_root().join("profiles")
}

/// `<run_root>/devices`: curated user device definitions.
#[must_use]
pub fn devices_dir() -> PathBuf {
    run_root().join("devices")
}

/// `<run_root>/devices/auto`: synthesized definitions.
#[must_use]
pub fn devices_auto_dir() -> PathBuf {
    devices_dir().join("auto")
}

/// `<run_root>/bindings`: saved onboard bind sets.
#[must_use]
pub fn bindings_dir() -> PathBuf {
    run_root().join("bindings")
}

/// `<run_root>/looks`: saved lighting looks and per-key maps.
#[must_use]
pub fn looks_dir() -> PathBuf {
    run_root().join("looks")
}

/// `<run_root>/backups`: device snapshots taken before risky writes.
#[must_use]
pub fn backups_dir() -> PathBuf {
    run_root().join("backups")
}

/// `<run_root>/active-profile`: name of the last applied profile.
#[must_use]
pub fn active_profile_path() -> PathBuf {
    run_root().join("active-profile")
}

/// Create `dir` and its parents.
pub fn ensure_dir(dir: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use std::ffi::OsString;

    static LOCK: Mutex<()> = Mutex::new(());

    fn env(pairs: &'static [(&'static str, &'static str)]) -> impl Fn(&str) -> Option<OsString> {
        move |k| {
            pairs
                .iter()
                .find(|(n, _)| *n == k)
                .map(|(_, v)| OsString::from(*v))
        }
    }

    #[test]
    fn data_dir_follows_platform_env_without_dirs_crate() {
        if cfg!(windows) {
            let d =
                data_dir_from(env(&[("LOCALAPPDATA", "C:\\Users\\u\\AppData\\Local")])).unwrap();
            assert_eq!(
                d,
                PathBuf::from("C:\\Users\\u\\AppData\\Local").join("neuron2")
            );
            assert_eq!(data_dir_from(env(&[])), None);
            assert_eq!(data_dir_from(env(&[("LOCALAPPDATA", "")])), None);
        } else {
            let d = data_dir_from(env(&[("HOME", "/home/u")])).unwrap();
            assert_eq!(d, PathBuf::from("/home/u/.local/share/neuron2"));
            let d = data_dir_from(env(&[("HOME", "/home/u"), ("XDG_DATA_HOME", "/x")])).unwrap();
            assert_eq!(d, PathBuf::from("/x/neuron2"));
            // A relative XDG_DATA_HOME is ignored per the spec.
            let d = data_dir_from(env(&[("HOME", "/h"), ("XDG_DATA_HOME", "rel")])).unwrap();
            assert_eq!(d, PathBuf::from("/h/.local/share/neuron2"));
            assert_eq!(data_dir_from(env(&[])), None);
        }
    }

    #[test]
    fn pin_overrides_and_restores_nested() {
        let _g = LOCK.lock().unwrap_or_else(PoisonError::into_inner);
        let a = std::env::temp_dir().join("n2-pin-a");
        let b = std::env::temp_dir().join("n2-pin-b");
        let before = run_root();
        {
            let _p1 = RunDirPin::to(&a);
            assert_eq!(run_root(), a);
            assert_eq!(profiles_dir(), a.join("profiles"));
            {
                let _p2 = RunDirPin::to(&b);
                assert_eq!(run_root(), b);
                assert_eq!(devices_auto_dir(), b.join("devices").join("auto"));
            }
            assert_eq!(run_root(), a, "inner pin restores the outer one");
        }
        assert_eq!(run_root(), before);
    }

    #[test]
    fn test_binaries_resolve_beside_themselves_not_into_user_config() {
        let _g = LOCK.lock().unwrap_or_else(PoisonError::into_inner);
        let exe_dir = std::env::current_exe()
            .unwrap()
            .parent()
            .unwrap()
            .to_path_buf();
        if std::env::var_os("NEURON2_RUN_DIR").is_none() {
            assert_eq!(run_root(), exe_dir);
        }
        assert!(is_cargo_scratch(Path::new("target/debug/deps")));
        assert!(!is_cargo_scratch(Path::new("target/debug")));
    }

    #[test]
    fn layout_hangs_off_the_root() {
        let _g = LOCK.lock().unwrap_or_else(PoisonError::into_inner);
        let r = std::env::temp_dir().join("n2-layout");
        let _p = RunDirPin::to(&r);
        for p in [
            bindings_dir(),
            looks_dir(),
            backups_dir(),
            devices_dir(),
            active_profile_path(),
        ] {
            assert!(p.starts_with(&r), "{}", p.display());
        }
        let made = r.join("x").join("y");
        ensure_dir(&made).unwrap();
        assert!(made.is_dir());
        let _ = std::fs::remove_dir_all(&r);
    }
}
