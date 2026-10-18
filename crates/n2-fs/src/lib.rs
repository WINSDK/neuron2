//! Filesystem layer: where neuron2 files live ([`paths`]), how they are written safely
//! ([`atomic`]) and how a damaged config is read without losing the user data ([`salvage`]).

pub mod atomic;
pub mod names;
pub mod paths;
pub mod salvage;

pub use atomic::atomic_write;
pub use paths::{RunDirPin, data_dir, run_root};
pub use salvage::SalvageLoad;
