//! Profiles: a named bundle of onboard settings (DPI stages, polling rate, brightness, a lighting
//! look and button bindings), saved and applied as one.
//!
//! - [`Profile`]: the data, with range/device validation, summary and field-level [`Profile::diff`].
//! - [`ProfileStore`] / [`Loaded`]: save, load, list, delete under the run root; loading old neuron
//!   profiles drops what neuron2 does not do and reports each drop as a warning (see [`migrate`]).
//! - [`Profile::apply`]: validate, then write through `n2_device::WriteGate`; returns an
//!   [`ApplyReport`] of what landed and what was skipped and why.
//! - [`backup`]: snapshot of the device's button table before bindings are rewritten.

mod apply;
pub mod backup;
mod capture;
#[cfg(test)]
mod device_tests;
mod diff;
pub mod migrate;
mod profile;
mod store;

pub use apply::{ApplyOptions, ApplyReport};
pub use diff::Change;
pub use migrate::Loaded;
pub use profile::{Profile, name_conflict};
pub use store::{ProfileEntry, ProfileStore, active, set_active};
