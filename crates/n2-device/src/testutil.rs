//! Shared unit-test helpers (compiled only under `cfg(test)`).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use crate::registry::builtin_def;
use crate::{Device, PollPolicy};
use n2_testkit::MockDevice;
use std::sync::Arc;

/// The built-in Naga definition over a mock handle.
pub fn naga_over(mock: &Arc<MockDevice>) -> Device {
    Device::with_transport(builtin_def("naga").unwrap(), 0xA7, Box::new(mock.handle()))
        .with_poll(PollPolicy::TEST)
}

/// The built-in BlackWidow definition over a mock handle.
pub fn widow_over(mock: &Arc<MockDevice>) -> Device {
    Device::with_transport(
        builtin_def("blackwidow").unwrap(),
        0x221,
        Box::new(mock.handle()),
    )
    .with_poll(PollPolicy::TEST)
}
