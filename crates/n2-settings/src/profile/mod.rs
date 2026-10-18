//! Profiles: a named bundle of onboard settings (DPI stages, polling rate, brightness, a lighting
//! look and button bindings), saved and applied as one.
//!
//! - [`Profile`]: the data, with range/device validation, summary and field-level [`Profile::diff`].
//! - [`Loaded`]: a parsed profile plus everything dropped to get it; loading old neuron profiles
//!   drops what neuron2 does not do and reports each drop as a warning (see [`migrate`]). The
//!   file store is [`crate::ProfileStore`].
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
pub(crate) mod model;

pub use apply::{ApplyOptions, ApplyReport};
pub use diff::Change;
pub use migrate::Loaded;
pub use model::{Profile, name_conflict};
