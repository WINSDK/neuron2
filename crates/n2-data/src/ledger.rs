//! The protocol ledger: every `(class, id, size)` opcode neuron2 speaks, named once, with its
//! confidence. The name IS the device definition's command name for that opcode. Device TOMLs
//! still carry the per-device command map; this is the code-side home so writes and reads never
//! re-derive a magic number, and [`crate::Capability::ops`] keys it by capability (one table for
//! "what a capability needs" and "what opcode that must be").
//!
//! Setter ids have the high bit clear, the matching getter is `id | 0x80`.

/// How far an opcode has been proven.
#[derive(Debug, PartialEq)]
pub enum Confidence {
    /// Confirmed on hardware (round-trip verified).
    Proven,
    /// Documented upstream (OpenRazer) but not re-verified here.
    Documented,
}

/// One protocol opcode.
#[derive(Debug, PartialEq)]
pub struct Op {
    pub name: &'static str,
    pub class: u8,
    pub id: u8,
    pub size: u8,
    pub confidence: Confidence,
}

impl Op {
    const fn new(name: &'static str, class: u8, id: u8, size: u8, confidence: Confidence) -> Op {
        Op {
            name,
            class,
            id,
            size,
            confidence,
        }
    }

    /// Is this a getter (high bit of the id set)?
    #[must_use]
    pub const fn is_getter(&self) -> bool {
        self.id & 0x80 != 0
    }
}

use Confidence::{Documented, Proven};

pub const FIRMWARE_VERSION: Op = Op::new("firmware_version", 0x00, 0x81, 0x02, Proven);
pub const SERIAL: Op = Op::new("serial", 0x00, 0x82, 0x16, Proven);
pub const DEVICE_MODE_GET: Op = Op::new("device_mode", 0x00, 0x84, 0x02, Proven);
pub const DEVICE_MODE_SET: Op = Op::new("set_device_mode", 0x00, 0x04, 0x02, Proven);
pub const POLLING_GET: Op = Op::new("polling_rate", 0x00, 0x85, 0x01, Proven);
pub const POLLING_SET: Op = Op::new("set_polling", 0x00, 0x05, 0x01, Proven);
pub const POLLING2_GET: Op = Op::new("polling2", 0x00, 0xC0, 0x01, Proven);
pub const POLLING2_SET: Op = Op::new("set_polling2", 0x00, 0x40, 0x02, Proven);
pub const DPI_GET: Op = Op::new("dpi", 0x04, 0x85, 0x07, Proven);
pub const DPI_SET: Op = Op::new("set_dpi", 0x04, 0x05, 0x07, Proven);
pub const DPI_STAGES_GET: Op = Op::new("dpi_stages", 0x04, 0x83, 0x26, Proven);
pub const DPI_STAGES_ACTIVE_GET: Op = Op::new("dpi_stages_active", 0x04, 0x86, 0x26, Proven);
pub const DPI_STAGES_SET: Op = Op::new("set_dpi_stages", 0x04, 0x06, 0x26, Proven);
pub const BUTTON_FUNCTION_SET: Op = Op::new("set_button_function", 0x02, 0x0C, 0x0A, Proven);
pub const BUTTON_FUNCTION_GET: Op = Op::new("button_function", 0x02, 0x8C, 0x0A, Proven);
pub const BUTTON_TABLE_GET: Op = Op::new("button_table", 0x02, 0x84, 0x0A, Documented);
pub const BRIGHTNESS_SET: Op = Op::new("set_brightness", 0x0F, 0x04, 0x03, Proven);
pub const BRIGHTNESS_GET: Op = Op::new("brightness", 0x0F, 0x84, 0x03, Proven);
pub const BATTERY_LEVEL: Op = Op::new("battery_level", 0x07, 0x80, 0x02, Proven);
pub const CHARGING_STATUS: Op = Op::new("charging_status", 0x07, 0x84, 0x02, Proven);
pub const STORAGE_INFO: Op = Op::new("storage_info", 0x06, 0x8E, 0x20, Proven);
pub const STORAGE_COUNTS: Op = Op::new("storage_counts", 0x06, 0x80, 0x20, Proven);
pub const STORAGE_DIRECTORY: Op = Op::new("storage_directory", 0x06, 0x8D, 0x20, Proven);
/// The active onboard profile slot (`05/84` -> `args[0]` = 1..=5). Read only, never set here.
/// Documented upstream (naga-companion, opensnek) and answered `01` on the Naga in a read-only
/// recon, but not round-trip proven: hence `Documented`.
pub const ONBOARD_PROFILE_GET: Op = Op::new("onboard_profile", 0x05, 0x84, 0x01, Documented);

/// How far writing a button function into an ONBOARD profile slot (`02/0C` with profile byte
/// 1..=5, read back through `02/8C` on the same slot) is proven. The frame itself is hardware-proven
/// on the direct profile 0, and `02/8C` reads of slot 1 are live; an onboard-slot WRITE and its
/// survival across a power cycle are only documented by third-party Naga V2 Pro tools
/// (naga-web-setup writes slot 1 and reads it back; naga-companion reports it persists). neuron
/// never sent one. Gate writes are read-back verified on the slot either way; this says whether
/// "survives a replug" has been confirmed on hardware.
pub const BUTTON_ONBOARD_WRITE: Confidence = Documented;

/// Every opcode above, for tests and `--list-protocol` style dumps.
pub const ALL: &[Op] = &[
    FIRMWARE_VERSION,
    SERIAL,
    DEVICE_MODE_GET,
    DEVICE_MODE_SET,
    POLLING_GET,
    POLLING_SET,
    POLLING2_GET,
    POLLING2_SET,
    DPI_GET,
    DPI_SET,
    DPI_STAGES_GET,
    DPI_STAGES_ACTIVE_GET,
    DPI_STAGES_SET,
    BUTTON_FUNCTION_SET,
    BUTTON_FUNCTION_GET,
    BUTTON_TABLE_GET,
    BRIGHTNESS_SET,
    BRIGHTNESS_GET,
    BATTERY_LEVEL,
    CHARGING_STATUS,
    STORAGE_INFO,
    STORAGE_COUNTS,
    STORAGE_DIRECTORY,
    ONBOARD_PROFILE_GET,
];

/// Device-mode argument values (`00/04` args `[mode, 0x00]`).
pub const MODE_NORMAL: u8 = 0x00;
pub const MODE_DRIVER: u8 = 0x03;

/// Look an opcode up by its ledger name.
#[must_use]
pub fn by_name(name: &str) -> Option<&'static Op> {
    ALL.iter().find(|o| o.name == name)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn names_are_unique_and_class_id_pairs_are_unique() {
        let mut names = std::collections::BTreeSet::new();
        let mut pairs = std::collections::BTreeSet::new();
        for o in ALL {
            assert!(names.insert(o.name), "duplicate name {}", o.name);
            assert!(
                pairs.insert((o.class, o.id)),
                "duplicate opcode {:02x}/{:02x}",
                o.class,
                o.id
            );
        }
    }

    #[test]
    fn getters_pair_with_setters() {
        // Same size and class; id differs by exactly the high bit for the get/set pairs.
        for (set, get) in [
            (POLLING_SET, POLLING_GET),
            (DPI_SET, DPI_GET),
            (DEVICE_MODE_SET, DEVICE_MODE_GET),
            (BRIGHTNESS_SET, BRIGHTNESS_GET),
            (BUTTON_FUNCTION_SET, BUTTON_FUNCTION_GET),
        ] {
            assert!(!set.is_getter() && get.is_getter());
            assert_eq!((set.class, set.id | 0x80), (get.class, get.id));
        }
    }

    #[test]
    fn by_name_finds_ops() {
        assert_eq!(by_name("set_dpi"), Some(&DPI_SET));
        assert_eq!(by_name("nope"), None);
    }
}
