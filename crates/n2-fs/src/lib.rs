//! Filesystem layer: where neuron2 files live ([`paths`]), which file names are usable
//! ([`names`]), how files are written safely and how a damaged file's bytes are kept before
//! anything can overwrite them ([`atomic`]: `atomic_write`, `backup_degraded`, `bad_path`).

pub mod atomic;
pub mod names;
pub mod paths;

pub use atomic::{atomic_write, backup_degraded, bad_path};
pub use paths::{RunDirPin, data_dir, run_root};
