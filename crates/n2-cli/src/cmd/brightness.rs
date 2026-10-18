//! `brightness`: lighting brightness in percent.

use super::{Ctx, store_for, verdict};
use crate::out::Out;
use crate::reading;
use crate::session::{self, Intent, Need};
use anyhow::Result;
use n2_data::Capability;
use n2_device::WriteGate;
use serde_json::json;

/// The device stores brightness in 0..=255, so a read-back can differ by a rounding step.
#[must_use]
pub fn close_enough(got: u8, want: u8) -> bool {
    got.abs_diff(want) <= 1
}

pub fn run(ctx: &Ctx<'_>, pct: Option<u8>, volatile: bool) -> Result<Out> {
    let Some(want) = pct else {
        let d = session::resolve(
            ctx.reg,
            ctx.pid,
            Need::Cap(Capability::Brightness),
            Intent::Read,
        )?;
        let got = reading::brightness_percent(&d)?;
        return Ok(Out::new(
            json!({ "percent": got, "requested": null, "verified": null }),
            format!("brightness: {got}%"),
        ));
    };
    let d = session::resolve(
        ctx.reg,
        ctx.pid,
        Need::Cap(Capability::SetBrightness),
        Intent::Write,
    )?;
    let gate = WriteGate::new(&d)?;
    gate.set_brightness(want, store_for(volatile))?;
    let got = reading::brightness_percent(&d)?;
    let ok = close_enough(got, want);
    Ok(Out::new(
        json!({ "percent": got, "requested": want, "verified": ok }),
        format!("brightness -> {got}%  [{}]", verdict(ok)),
    ))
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
