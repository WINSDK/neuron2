//! Where a write lands, and the DPI stage model.

/// Where a write lands. `Volatile` = NOSTORE (live, reverts on power-cycle); `Persist` = VARSTORE
/// (flashed to the device's onboard memory - survives with zero software running).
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
}
