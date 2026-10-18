//! Device definitions and the open-device handle.
//!
//! * [`Registry`] - every known [`DeviceDef`] (built-ins, curated `devices/*.toml`, synthesized
//!   `devices/auto/*.toml`), pipe resolution and "what is connected".
//! * [`Device`] - one open control pipe. Reads are free; setter opcodes are refused here and can only
//!   be sent through `Device::exec_setter`, which `n2_writes::WriteGate` alone calls.
//! * [`read`] - typed getters (firmware, battery, DPI, stages, polling, brightness, storage, buttons).
//! * [`discover`] / [`synth`] - registry-free fingerprinting and the autoprobe that synthesizes a
//!   definition for an unknown Razer pipe.
//!
//! Pure data models (the definition, [`Capability`], stores and colours) live in `n2-data`; this
//! crate holds the behaviour that uses them.

#![forbid(unsafe_code)]

pub mod device;
pub mod discover;
pub mod read;
pub mod registry;
pub mod synth;
mod wire_exec;

#[cfg(test)]
mod testutil;

pub use device::{Device, SetterCall, matches_control};
pub use n2_data::{
    ButtonSpec, Capability, CommandSpec, ControlInterface, Custody, DefOrigin, DeviceDef, DpiStage,
    LightingDef, LightingProtocol, Mode, Rgb, Store,
};
pub use read::{ButtonRecord, DpiTable, Storage};
pub use registry::{Connected, Registry, builtin_def, parse_def, validate_def};
pub use wire_exec::{PollPolicy, is_setter};

/// Razer's USB vendor id.
pub const RAZER_VID: u16 = 0x1532;
/// HID feature report length of the `razer_report` control pipe (1 report-id byte + 90).
pub const RAZER_FEATURE_LEN: u16 = 91;
