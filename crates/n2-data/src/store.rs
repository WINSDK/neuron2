//! Where a write lands ([`Store`]), which button profile a record lives in ([`ButtonSlot`]), and
//! the DPI stage model.

/// Where a write lands, also called the "plane" in docs and messages. `Volatile` = NOSTORE (live,
/// reverts on power-cycle); `Persist` = VARSTORE (flashed to the device's onboard memory -
/// survives with zero software running). Every API that picks a plane takes a `Store` (a
/// profile's `persist` flag and the CLI's `--volatile` / `--persist` flags map onto it).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Store {
    Volatile,
    Persist,
}

impl Store {
    /// The varstore argument byte on the wire.
    #[must_use]
    pub fn byte(self) -> u8 {
        match self {
            Store::Volatile => 0x00,
            Store::Persist => 0x01,
        }
    }

    #[must_use]
    pub fn from_persist(persist: bool) -> Self {
        if persist {
            Store::Persist
        } else {
            Store::Volatile
        }
    }

    #[must_use]
    pub fn is_persist(self) -> bool {
        self == Store::Persist
    }
}

/// Which firmware button profile a button-function record is read from or written to: `Direct`
/// (profile 0, the live, volatile one) or `Onboard(1..=5)` (stored on the device). Not a [`Store`]:
/// onboard button storage is per profile slot, not a varstore byte. A button write on
/// `Store::Persist` lands in `Direct` and then in the device's persist slot (its active onboard
/// profile; see `n2_device::read::button_persist_slot`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ButtonSlot {
    Direct,
    Onboard(u8),
}

impl std::fmt::Display for ButtonSlot {
    /// `live profile` or `onboard slot N`: how tables and messages name the slot.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ButtonSlot::Direct => f.write_str("live profile"),
            ButtonSlot::Onboard(n) => write!(f, "onboard slot {n}"),
        }
    }
}

impl ButtonSlot {
    /// The highest onboard profile slot.
    pub const MAX_ONBOARD: u8 = 5;

    /// An onboard slot (stored on the device), not the live direct profile.
    #[must_use]
    pub fn is_onboard(self) -> bool {
        matches!(self, ButtonSlot::Onboard(_))
    }

    /// The profile byte on the wire (`0` direct, `1..=5` onboard).
    #[must_use]
    pub fn byte(self) -> u8 {
        match self {
            ButtonSlot::Direct => 0,
            ButtonSlot::Onboard(n) => n,
        }
    }

    /// From the wire byte; `None` above [`ButtonSlot::MAX_ONBOARD`].
    #[must_use]
    pub fn from_byte(b: u8) -> Option<Self> {
        match b {
            0 => Some(ButtonSlot::Direct),
            1..=Self::MAX_ONBOARD => Some(ButtonSlot::Onboard(b)),
            _ => None,
        }
    }
}

/// One DPI stage as it sits in the device's stage table.
#[derive(Debug, Clone, PartialEq)]
pub struct DpiStage {
    /// X resolution (DPI). Big-endian on the wire.
    pub x: u16,
    /// Y resolution (DPI). Mouse stages are usually symmetric (`x == y`).
    pub y: u16,
}

impl DpiStage {
    #[must_use]
    pub fn symmetric(dpi: u16) -> Self {
        DpiStage { x: dpi, y: dpi }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn store_bytes_and_flag() {
        assert_eq!(Store::Volatile.byte(), 0);
        assert_eq!(Store::Persist.byte(), 1);
        assert_eq!(Store::from_persist(true), Store::Persist);
        assert_eq!(Store::from_persist(false), Store::Volatile);
        assert!(Store::Persist.is_persist() && !Store::Volatile.is_persist());
    }

    #[test]
    fn button_slots_round_trip_their_byte() {
        for b in 0..=5 {
            assert_eq!(ButtonSlot::from_byte(b).unwrap().byte(), b);
        }
        assert_eq!(ButtonSlot::from_byte(0), Some(ButtonSlot::Direct));
        assert_eq!(ButtonSlot::from_byte(6), None);
    }

    #[test]
    fn button_slots_name_themselves() {
        assert_eq!(ButtonSlot::Direct.to_string(), "live profile");
        assert_eq!(ButtonSlot::Onboard(2).to_string(), "onboard slot 2");
        assert!(ButtonSlot::Onboard(1).is_onboard() && !ButtonSlot::Direct.is_onboard());
    }
}
