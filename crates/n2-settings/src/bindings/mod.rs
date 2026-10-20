//! Onboard button bindings: a button on the device is bound to a key, a mouse button or a DPI-step
//! action, and written to device memory. Nothing here runs on the host after the write.
//!
//! - [`Button`], [`MouseButton`], [`DpiStep`], [`Output`]: the vocabulary (what firmware can express).
//! - [`key`]: key-name grammar (`ctrl+shift+s`) and HID usage tables.
//! - [`record`]: [`Output`] <-> the 7-byte firmware button-function record, and device reads.
//! - [`BindingSet`]: button -> output, validated against a device's button table, persisted as TOML
//!   entries (`[[bind]] button = 5, to = "ctrl+s"`), applied through `n2_device::WriteGate`.

#[cfg(test)]
mod device_tests;
pub mod key;
mod output;
pub mod record;
mod set;

pub use output::{Button, DpiStep, MouseButton, Output};
pub use record::{decode, encode, read_record};
pub use set::{ApplyOutcome, BindChange, BindingSet, slots_label};
