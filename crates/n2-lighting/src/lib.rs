//! Static lighting, saved looks and per-key maps (onboard).
//!
//! * [`Look`] - a static colour and/or a per-key map; applies itself through `n2_device::WriteGate`
//!   (this crate issues no opcodes of its own).
//! * [`layout`] - key layouts as data (`layouts/*.toml`, embedded with `include_str!`): key name to
//!   LED cell.
//! * [`store`] - saved looks under `<run root>/looks/`.
//!
//! The pure lighting wire builders (static effect, custom-frame rows, display command) live with the
//! gate in `n2_device::writes::lightwire`, next to the opcodes they emit.

#![forbid(unsafe_code)]

pub mod layout;
mod look;
pub mod store;

pub use layout::KeyLayout;
pub use look::{Applied, Look};
