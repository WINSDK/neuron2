//! n2-testkit: test-only instruments. A dev-dependency of the other crates; never ships.
//!
//! * [`device`] - [`MockDevice`], a scriptable `razer_report` phantom (answers, stateful
//!   registers, parroting firmware) with FAULT INJECTION ([`Fault`]): silence, cross-talk, garbage,
//!   bad CRC, short reads, blips and unplugging.
//! * [`tape`] - record and replay raw feature-report conversations ([`Tape`], [`Recorder`],
//!   [`TapePlayer`]) so tests can run against recorded reality.
//! * [`rng`] - a tiny deterministic xorshift generator ([`Rng`]) for property-style sweeps,
//!   no external RNG or proptest.
//!
//! Install a phantom on the transport bus with [`bus`]; hold [`lock`] while you do, because the
//! backend policy is process-global.

pub mod device;
pub mod rng;
pub mod tape;

pub use device::{Fault, MockDevice, MockHandle, Plugged};
pub use rng::Rng;
pub use tape::{Event, Recorder, Tape, TapePlayer};

use n2_transport::BackendGuard;
use n2_transport::mock::MockBackend;
use std::sync::{Arc, MutexGuard};

/// Serialize tests that touch the process-global transport policy.
pub fn lock() -> MutexGuard<'static, ()> {
    n2_transport::mock::test_lock()
}

/// Install a bus holding `devices` until the guard drops. Call [`lock`] first.
pub fn bus(devices: &[Arc<MockDevice>]) -> BackendGuard {
    let mut b = MockBackend::new();
    for d in devices {
        b = b.with(Arc::new(device::Plugged(d.clone())));
    }
    b.install()
}
