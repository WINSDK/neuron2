//! Shared unit-test helpers (compiled only under `cfg(test)`).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use crate::registry::builtin_def;
use crate::{Device, PollPolicy};
use n2_testkit::MockDevice;
use std::sync::Arc;
use std::time::Duration;

/// A fast reply-wait so mock conversations do not pay the 10 ms hardware grain.
pub const FAST: PollPolicy = PollPolicy {
    interval: Duration::from_millis(1),
    polls: 24,
    rearm_every: 12,
};

/// The built-in Naga definition over a mock handle.
pub fn naga_over(mock: &Arc<MockDevice>) -> Device {
    Device::with_transport(builtin_def("naga").unwrap(), 0xA7, Box::new(mock.handle()))
        .with_poll(FAST)
}

/// The built-in BlackWidow definition over a mock handle.
pub fn widow_over(mock: &Arc<MockDevice>) -> Device {
    Device::with_transport(
        builtin_def("blackwidow").unwrap(),
        0x221,
        Box::new(mock.handle()),
    )
    .with_poll(FAST)
}
