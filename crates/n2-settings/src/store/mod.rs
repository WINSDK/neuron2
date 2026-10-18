//! The file stores, one pattern: a struct that owns its directory and offers `save` / `load` /
//! `list` / `delete` (plus `path`). [`LookStore`] keeps saved looks (strict names, a damaged file
//! is an error), [`ProfileStore`] keeps profiles (sanitised, case-folded names, a damaged file is
//! kept as `.bad`, old formats migrate). Both use `n2_fs::names` for the reserved-name rule and
//! `save_file` for the create-directory-then-atomic-write step.

mod looks;
mod profiles;

pub use looks::{LookStore, MAX_LOOK_NAME_LEN};
pub use profiles::{ProfileEntry, ProfileStore, active, set_active};

use anyhow::{Context, Result};
use std::path::Path;

/// Create `dir` if needed, then write `bytes` to `path` (inside `dir`) atomically.
pub(crate) fn save_file(dir: &Path, path: &Path, bytes: &[u8]) -> Result<()> {
    n2_fs::paths::ensure_dir(dir).with_context(|| format!("cannot create {}", dir.display()))?;
    n2_fs::atomic_write(path, bytes).with_context(|| format!("cannot write {}", path.display()))
}
