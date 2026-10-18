//! Semantic device capabilities - the MEANING of a feature, decoupled from the per-device
//! class/id opcodes (which live in the device TOMLs). [`crate::DeviceDef::supports`] resolves a
//! capability to the registry command(s) it needs.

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

    /// The registry command name(s) this capability needs (all must be present).
    #[must_use]
    pub fn required_commands(self) -> &'static [&'static str] {
        match self {
            Capability::Dpi => &["dpi"],
            Capability::SetDpi => &["set_dpi"],
            // the configured list (04/86), the table stage reads and verifies use
            Capability::DpiStages => &["dpi_stages_active"],
            Capability::SetDpiStages => &["set_dpi_stages"],
            Capability::Polling => &["polling_rate"],
            Capability::SetPolling => &["set_polling"],
            Capability::Polling2 => &["polling2"],
            Capability::SetPolling2 => &["set_polling2"],
            Capability::Brightness => &["brightness"],
            Capability::SetBrightness => &["set_brightness"],
            Capability::Battery => &["battery_level"],
            Capability::Storage => &["storage_info"],
            Capability::Lighting => &[],
            Capability::ButtonFunction => &["set_button_function", "button_function"],
        }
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
                assert!(!c.required_commands().is_empty(), "{c:?} needs a command");
            }
        }
    }
}
