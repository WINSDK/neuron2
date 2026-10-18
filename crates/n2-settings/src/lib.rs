//! Saved, user-meaningful settings and their file stores (was n2-lighting, n2-bindings and
//! n2-profile; merged by REFACTOR_PLAN S3). Everything here writes through
//! `n2_device::WriteGate`; this crate issues no opcodes of its own.
//!
//! * [`look`] - [`Look`]: a static colour and/or a per-key map.
//! * [`layout`] - [`KeyLayout`]: key layouts as data (`layouts/*.toml`, embedded with
//!   `include_str!`), key name to LED cell.
//! * [`bindings`] - [`BindingSet`]: button -> key / mouse button / DPI step, the firmware record
//!   codec and the key grammar.
//! * [`profile`] - [`Profile`]: a named bundle of all of the above plus DPI, polling and
//!   brightness; capture, diff, apply, migration of old files, button-table backups.
//! * [`store`] - the file stores: [`LookStore`] (`<run root>/looks/`) and [`ProfileStore`]
//!   (`<run root>/profiles/`), one pattern (a struct owning its directory with
//!   `save` / `load` / `list` / `delete`), sharing `n2_fs::names` and one atomic-save helper.

#![forbid(unsafe_code)]

pub mod bindings;
pub mod layout;
pub mod look;
pub mod profile;
pub mod store;

pub use bindings::{ApplyOutcome, BindChange, BindingSet, Button, DpiStep, MouseButton, Output};
pub use layout::KeyLayout;
pub use look::{Applied, Look};
pub use profile::{ApplyOptions, ApplyReport, Change, Loaded, Profile, name_conflict};
pub use store::{LookStore, ProfileEntry, ProfileStore, active, set_active};
