//! `brightness`: lighting brightness in percent.

use crate::cmd::{Ctx, store_for, store_label};
use crate::out::{Change, Out, change_table};
use crate::table::Table;
use anyhow::Result;
use n2_data::Capability;
use n2_device::WriteGate;
use n2_device::read;
use n2_device::{Intent, Need};

/// The device stores brightness in 0..=255, so a read-back can differ by a rounding step.
#[must_use]
pub fn close_enough(got: u8, want: u8) -> bool {
    got.abs_diff(want) <= 1
}

pub fn run(ctx: &Ctx<'_>, pct: Option<u8>, volatile: bool) -> Result<Out> {
    let Some(want) = pct else {
        let d = ctx
            .reg
            .resolve(ctx.pid, Need::Cap(Capability::Brightness), Intent::Read)?;
        let got = read::brightness_percent(&d)?;
        let mut t = Table::new(&["BRIGHTNESS"]).title("brightness").right(0);
        t.push([format!("{got}%")]);
        return Ok(Out::one(t));
    };
    let d = ctx
        .reg
        .resolve(ctx.pid, Need::Cap(Capability::SetBrightness), Intent::Write)?;
    let was = read::brightness_percent(&d).ok();
    let gate = WriteGate::new(&d)?;
    gate.set_brightness(want, store_for(volatile))?;
    let got = read::brightness_percent(&d)?;
    let ok = close_enough(got, want);
    Ok(Out::one(change_table(
        &format!("brightness ({})", store_label(volatile)),
        &[Change::new(
            "brightness",
            was.map(|w| format!("{w}%")),
            format!("{want}%"),
            format!("{got}%"),
            ok,
        )],
    )))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn rounding_tolerance_is_one_step() {
        assert!(close_enough(50, 50));
        assert!(close_enough(51, 50));
        assert!(!close_enough(53, 50));
    }
}
