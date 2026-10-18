#![forbid(unsafe_code)]

//! Shared pure data models. No I/O, no hardware, no behaviour beyond trivial queries.
//!
//! Everything that more than one layer needs to NAME lives here, so the behavioural crates above
//! (device, writes, lighting, bindings, profile) never depend on each other just to share a type.
//!
//! * [`def`] - the device definition model deserialized from `devices/*.toml`.
//! * [`capability`] - the semantic [`Capability`] enum and its command mapping.
//! * [`colour`] - [`Rgb`].
//! * [`store`] - [`Store`] (volatile vs persisted), [`DpiStage`].
//! * [`ledger`] - every protocol opcode ([`ledger::Op`]), keyed by capability through
//!   [`Capability::ops`].
//! * [`error`] - [`ErrorKind`]: what went wrong, carried inside `anyhow` and found by downcast.

pub mod capability;
pub mod colour;
pub mod def;
pub mod error;
pub mod ledger;
pub mod store;

pub use capability::Capability;
pub use colour::Rgb;
pub use def::{
    ButtonSpec, CommandSpec, ControlInterface, Custody, DefOrigin, DeviceDef, LightingDef,
    LightingProtocol, Mode,
};
pub use error::{ErrorKind, KindError, Subject, kind_of};
pub use store::{ButtonSlot, DpiStage, Store};
