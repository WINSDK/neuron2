//! Semantic device capabilities - the MEANING of a feature, decoupled from the per-device
//! class/id opcodes (which live in the device TOMLs). [`crate::DeviceDef::supports`] resolves a
//! capability to the registry command(s) it needs, through the ledger opcodes of
//! [`Capability::ops`].

use crate::ledger::{self, Op};

/// A semantic device capability. Scope is onboard-only: DPI, polling, brightness, lighting,
/// battery/storage reads and firmware button functions.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Capability {
    /// Read the current sensitivity (DPI).
    Dpi,
    /// Write a single DPI value.
    SetDpi,
    /// Read the configured DPI-stage list.
    DpiStages,
    /// Write the DPI-stage list.
    SetDpiStages,
    /// Read the legacy polling-rate divisor.
    Polling,
    /// Write the legacy polling-rate divisor.
    SetPolling,
    /// Hi-res (HyperPolling) read.
    Polling2,
    /// Hi-res (HyperPolling) write, up to 8000 Hz.
    SetPolling2,
    /// Read lighting brightness.
    Brightness,
    /// Write lighting brightness.
    SetBrightness,
    /// Battery level read.
    Battery,
    /// Onboard storage pool.
    Storage,
    /// Any unified lighting (a `[lighting]` block is present).
    Lighting,
    /// Reassign what a button emits in firmware, read-back verified.
    ButtonFunction,
}

impl Capability {
    /// All capabilities, for enumeration.
    pub const ALL: [Capability; 14] = [
        Capability::Dpi,
        Capability::SetDpi,
        Capability::DpiStages,
        Capability::SetDpiStages,
        Capability::Polling,
        Capability::SetPolling,
        Capability::Polling2,
        Capability::SetPolling2,
        Capability::Brightness,
        Capability::SetBrightness,
        Capability::Battery,
        Capability::Storage,
        Capability::Lighting,
        Capability::ButtonFunction,
    ];

    /// The protocol opcodes this capability needs, all present in the definition under their
    /// ledger name AND with the ledger's opcode. The single table behind
    /// [`crate::DeviceDef::supports`] and the write gate's opcode checks.
    #[must_use]
    pub fn ops(self) -> &'static [Op] {
        match self {
            Capability::Dpi => &[ledger::DPI_GET],
            Capability::SetDpi => &[ledger::DPI_SET],
            // the configured list (04/86), the table stage reads and verifies use
            Capability::DpiStages => &[ledger::DPI_STAGES_ACTIVE_GET],
            Capability::SetDpiStages => &[ledger::DPI_STAGES_SET],
            Capability::Polling => &[ledger::POLLING_GET],
            Capability::SetPolling => &[ledger::POLLING_SET],
            Capability::Polling2 => &[ledger::POLLING2_GET],
            Capability::SetPolling2 => &[ledger::POLLING2_SET],
            Capability::Brightness => &[ledger::BRIGHTNESS_GET],
            Capability::SetBrightness => &[ledger::BRIGHTNESS_SET],
            Capability::Battery => &[ledger::BATTERY_LEVEL],
            Capability::Storage => &[ledger::STORAGE_INFO],
            Capability::Lighting => &[],
            Capability::ButtonFunction => {
                &[ledger::BUTTON_FUNCTION_SET, ledger::BUTTON_FUNCTION_GET]
            }
        }
    }

    /// The registry command names this capability needs (the names of [`Capability::ops`]).
    pub fn required_commands(self) -> impl Iterator<Item = &'static str> {
        self.ops().iter().map(|o| o.name)
    }

    /// Whether the capability additionally requires a `[lighting]` block (a structural fact).
    #[must_use]
    pub fn requires_lighting(self) -> bool {
        matches!(self, Capability::Lighting)
    }

    /// A short, human label for the capability.
    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Capability::Dpi => "DPI (read)",
            Capability::SetDpi => "DPI (set)",
            Capability::DpiStages => "DPI stages (read)",
            Capability::SetDpiStages => "DPI stages (set)",
            Capability::Polling => "polling rate (read)",
            Capability::SetPolling => "polling rate (set)",
            Capability::Polling2 => "hi-res polling (read)",
            Capability::SetPolling2 => "hi-res polling (set)",
            Capability::Brightness => "brightness (read)",
            Capability::SetBrightness => "brightness (set)",
            Capability::Battery => "battery",
            Capability::Storage => "onboard storage",
            Capability::Lighting => "lighting",
            Capability::ButtonFunction => "button functions (set)",
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn only_lighting_requires_lighting_and_labels_are_unique() {
        let mut labels = std::collections::BTreeSet::new();
        for c in Capability::ALL {
            assert_eq!(c.requires_lighting(), c == Capability::Lighting);
            assert!(labels.insert(c.label()), "duplicate label {}", c.label());
            if c != Capability::Lighting {
                assert!(!c.ops().is_empty(), "{c:?} needs a command");
            }
        }
    }
}
