//! Device definitions and the open-device handle.
//!
//! * [`Registry`] - every known [`DeviceDef`] (built-ins, curated `devices/*.toml`, synthesized
//!   `devices/auto/*.toml`), pipe resolution and "what is connected".
//! * [`Device`] - one open control pipe. Reads are free; setter opcodes are refused on every read
//!   path. The setter path (`Device::exec_setter`) is crate-private: the only public way to write is
//!   [`WriteGate`].
//! * [`writes`] - [`WriteGate`], the single entry point for verified hardware writes, plus the pure
//!   payload and lighting-report builders it sends.
//! * [`read`] - typed getters (firmware, battery, DPI, stages, polling, brightness, storage, buttons).
//! * [`discover`] / [`synth`] - registry-free fingerprinting and the autoprobe that synthesizes a
//!   definition for an unknown Razer pipe.
//!
//! Pure data models (the definition, `Capability`, stores and colours) live in `n2-data` and are
//! imported from there (this crate does not re-export them); this crate holds the behaviour that
//! uses them.

#![forbid(unsafe_code)]

pub mod device;
pub mod discover;
pub mod read;
pub mod registry;
pub mod synth;
mod wire_exec;
pub mod writes;

#[cfg(test)]
mod testutil;

pub use device::{Device, matches_control};
pub use read::{ButtonRecord, DpiTable, Storage};
pub use registry::{Connected, Intent, Need, Registry, builtin_def, parse_def, validate_def};
pub use wire_exec::{PollPolicy, is_setter};
pub use writes::{WriteGate, set_writes_paused, writes_paused};

/// Razer's USB vendor id.
pub const RAZER_VID: u16 = 0x1532;
/// HID feature report length of the `razer_report` control pipe (1 report-id byte + 90).
pub const RAZER_FEATURE_LEN: u16 = 91;

/// Is `info` a Razer `razer_report` control pipe (Razer vendor id, 91-byte feature report)? The
/// one spelling of that test: discovery, adoption and "unknown device" listings all use it.
#[must_use]
pub fn is_razer_control_pipe(info: &n2_transport::HidDeviceInfo) -> bool {
    info.vid == RAZER_VID && info.feature_len == RAZER_FEATURE_LEN
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn a_control_pipe_is_razer_and_91_bytes() {
        let mut i = n2_transport::HidDeviceInfo {
            vid: RAZER_VID,
            pid: 0xA7,
            usage_page: 1,
            usage: 2,
            feature_len: RAZER_FEATURE_LEN,
            input_len: 0,
            output_len: 0,
            path: n2_transport::DevicePath::from_native("x"),
            product: String::new(),
        };
        assert!(is_razer_control_pipe(&i));
        i.feature_len = 64;
        assert!(!is_razer_control_pipe(&i));
        i.feature_len = RAZER_FEATURE_LEN;
        i.vid = 0x046D;
        assert!(!is_razer_control_pipe(&i));
    }
}
