//! Pure payload builders for the setters the gate issues. No I/O: every byte layout is testable
//! without a device.

use crate::read::{DPI_STAGE_STRIDE, DPI_STAGES_SIZE};
use anyhow::{Result, bail};
use n2_data::{DpiStage, ErrorKind, Store, Subject};

pub use crate::read::MAX_DPI_STAGES;

/// Lowest DPI the gate will write (Razer sensors do not go below 100).
pub const DPI_MIN: u16 = 100;
/// Highest DPI the gate will write. The single source of the DPI range: profiles and the command
/// line use these constants too.
pub const DPI_MAX: u16 = 45_000;
/// The polling rates the legacy divisor command (`00/05`) can express.
pub const LEGACY_POLLING_HZ: [u32; 4] = [125, 250, 500, 1000];
/// The polling rates the hi-res command (`00/40`) can express.
pub const HIRES_POLLING_HZ: [u32; 7] = [125, 250, 500, 1000, 2000, 4000, 8000];

/// Reject a DPI value outside what Razer hardware accepts.
pub fn check_dpi(x: u16, y: u16) -> Result<()> {
    for (axis, v) in [("x", x), ("y", y)] {
        if !(DPI_MIN..=DPI_MAX).contains(&v) {
            bail!("DPI {axis}={v} is outside the supported range {DPI_MIN}..={DPI_MAX}");
        }
    }
    Ok(())
}

/// `04/05` args: `[varstore, X_hi, X_lo, Y_hi, Y_lo, 0, 0]`.
#[must_use]
pub fn dpi_args(x: u16, y: u16, store: Store) -> [u8; 7] {
    let (xb, yb) = (x.to_be_bytes(), y.to_be_bytes());
    [store.byte(), xb[0], xb[1], yb[0], yb[1], 0, 0]
}

/// Which stage a table actually lands on, given a requested 0-based index: an out-of-range request
/// is CLAMPED to the last stage rather than refused. One function so the payload and any caller's
/// notion of "active" can never drift apart.
#[must_use]
pub fn active_index(stage_count: usize, active: u8) -> usize {
    usize::from(active).min(stage_count.saturating_sub(1))
}

/// Build the DPI-stage SET payload (`04/06`) from a stage list and a 0-based active index.
///
/// Layout (the exact inverse of the read at `04/86`):
/// `[varstore, active(1-BASED), count, {stage_id(1-based), X_hi, X_lo, Y_hi, Y_lo, 0, 0} * count]`.
/// An active byte of 0 makes the firmware REJECT the whole write (probed live). The buffer is
/// [`DPI_STAGES_SIZE`] long; unused slots stay zero.
pub fn build_dpi_stages_payload(stages: &[DpiStage], active: u8, store: Store) -> Result<Vec<u8>> {
    if stages.is_empty() {
        bail!(
            ErrorKind::BadInput(Subject::DpiStages)
                .error("refusing to write an empty DPI stage table")
        );
    }
    if stages.len() > MAX_DPI_STAGES {
        bail!(ErrorKind::BadInput(Subject::DpiStages).error(format!(
            "too many DPI stages: {} (the device table holds at most {MAX_DPI_STAGES})",
            stages.len()
        )));
    }
    for s in stages {
        check_dpi(s.x, s.y)?;
    }
    let mut buf = vec![0u8; usize::from(DPI_STAGES_SIZE)];
    buf[0] = store.byte();
    buf[1] = active_index(stages.len(), active) as u8 + 1;
    buf[2] = stages.len() as u8;
    for (i, s) in stages.iter().enumerate() {
        let off = 3 + i * DPI_STAGE_STRIDE;
        buf[off] = i as u8 + 1;
        buf[off + 1..off + 3].copy_from_slice(&s.x.to_be_bytes());
        buf[off + 3..off + 5].copy_from_slice(&s.y.to_be_bytes());
    }
    Ok(buf)
}

/// Legacy polling divisor byte (`00/05`): 1000 -> 1, 500 -> 2, 250 -> 4, 125 -> 8. Only exact tiers.
#[must_use]
pub fn polling_divisor(hz: u32) -> Option<u8> {
    match hz {
        1000 => Some(1),
        500 => Some(2),
        250 => Some(4),
        125 => Some(8),
        _ => None,
    }
}

/// Hi-res polling code (`00/40`, OpenRazer polling2). Only exact tiers.
#[must_use]
pub fn polling2_code(hz: u32) -> Option<u8> {
    match hz {
        8000 => Some(0x01),
        4000 => Some(0x02),
        2000 => Some(0x04),
        1000 => Some(0x08),
        500 => Some(0x10),
        250 => Some(0x20),
        125 => Some(0x40),
        _ => None,
    }
}

/// Brightness percentage to the device's 0..=255 level.
#[must_use]
pub fn brightness_level(pct: u8) -> u8 {
    (u16::from(pct.min(100)) * 255 / 100) as u8
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use n2_data::kind_of;

    #[test]
    fn dpi_args_are_big_endian_with_the_plane_first() {
        assert_eq!(
            dpi_args(0x0320, 0x7530, Store::Volatile),
            [0, 0x03, 0x20, 0x75, 0x30, 0, 0]
        );
        assert_eq!(dpi_args(100, 100, Store::Persist)[0], 1);
    }

    #[test]
    fn dpi_range_is_enforced_per_axis() {
        assert!(check_dpi(100, 45_000).is_ok());
        assert!(check_dpi(99, 800).unwrap_err().to_string().contains("x=99"));
        assert!(
            check_dpi(800, 45_001)
                .unwrap_err()
                .to_string()
                .contains("y=45001")
        );
        assert!(check_dpi(0, 0).is_err());
    }

    #[test]
    fn stage_payload_matches_the_proven_layout() {
        let p = build_dpi_stages_payload(
            &[
                DpiStage::symmetric(800),
                DpiStage {
                    x: 30_000,
                    y: 6_400,
                },
            ],
            1,
            Store::Persist,
        )
        .unwrap();
        assert_eq!(p.len(), 38);
        assert_eq!(&p[..3], &[1, 2, 2], "store, active is 1-based, count");
        assert_eq!(&p[3..10], &[1, 0x03, 0x20, 0x03, 0x20, 0, 0]);
        assert_eq!(&p[10..17], &[2, 0x75, 0x30, 0x19, 0x00, 0, 0]);
        assert!(p[17..].iter().all(|&b| b == 0));
    }

    #[test]
    fn active_stage_clamps_to_the_last_and_is_never_zero_on_the_wire() {
        let two = [DpiStage::symmetric(800), DpiStage::symmetric(1600)];
        assert_eq!(
            build_dpi_stages_payload(&two, 0, Store::Volatile).unwrap()[1],
            1
        );
        assert_eq!(
            build_dpi_stages_payload(&two, 200, Store::Volatile).unwrap()[1],
            2
        );
        assert_eq!(active_index(0, 5), 0);
        assert_eq!(active_index(3, 9), 2);
    }

    #[test]
    fn stage_lists_are_validated() {
        assert!(build_dpi_stages_payload(&[], 0, Store::Volatile).is_err());
        let six = vec![DpiStage::symmetric(800); 6];
        assert_eq!(
            kind_of(&build_dpi_stages_payload(&six, 0, Store::Volatile).unwrap_err()),
            Some(ErrorKind::BadInput(Subject::DpiStages))
        );
        let five = vec![DpiStage::symmetric(800); 5];
        assert!(build_dpi_stages_payload(&five, 4, Store::Volatile).is_ok());
        assert!(build_dpi_stages_payload(&[DpiStage::symmetric(5)], 0, Store::Volatile).is_err());
    }

    #[test]
    fn polling_tiers_are_exact() {
        for (hz, d) in [(1000, 1), (500, 2), (250, 4), (125, 8)] {
            assert_eq!(polling_divisor(hz), Some(d));
        }
        assert_eq!(polling_divisor(2000), None);
        assert_eq!(polling_divisor(999), None);
        for (hz, c) in [
            (8000, 1),
            (4000, 2),
            (2000, 4),
            (1000, 8),
            (500, 0x10),
            (250, 0x20),
            (125, 0x40),
        ] {
            assert_eq!(polling2_code(hz), Some(c));
        }
        assert_eq!(polling2_code(3000), None);
        // The tier lists are exactly the rates the encoders accept.
        for hz in (0..=9000).step_by(125) {
            assert_eq!(
                polling_divisor(hz).is_some(),
                LEGACY_POLLING_HZ.contains(&hz),
                "{hz}"
            );
            assert_eq!(
                polling2_code(hz).is_some(),
                HIRES_POLLING_HZ.contains(&hz),
                "{hz}"
            );
        }
        // The write codes invert through the read decoder.
        for hz in [8000, 4000, 2000, 1000, 500, 250, 125] {
            assert_eq!(
                crate::read::polling2_code_to_hz(polling2_code(hz).unwrap()),
                hz
            );
        }
    }

    #[test]
    fn brightness_scales_and_clamps() {
        assert_eq!([0, 50, 100, 200].map(brightness_level), [0, 127, 255, 255]);
    }
}
