//! `polling`: the report rate in Hz.

use super::{Ctx, verdict};
use crate::out::Out;
use crate::reading;
use crate::session::{self, Intent, Need};
use anyhow::{Result, bail};
use n2_data::{Capability, DeviceDef};
use n2_writes::WriteGate;
use serde_json::json;

const LEGACY: [u32; 4] = [125, 250, 500, 1000];
const HIRES: [u32; 7] = [125, 250, 500, 1000, 2000, 4000, 8000];

/// The rates this device's definition lets us write.
#[must_use]
pub fn allowed_rates(def: &DeviceDef) -> &'static [u32] {
    if def.supports(Capability::SetPolling2) {
        &HIRES
    } else if def.supports(Capability::SetPolling) {
        &LEGACY
    } else {
        &[]
    }
}

/// Reject a rate the device cannot take: snapping silently would report a write that did not
/// happen.
pub fn validate(def: &DeviceDef, hz: u32) -> Result<()> {
    let ok = allowed_rates(def);
    if !ok.contains(&hz) {
        let list: Vec<String> = ok.iter().map(ToString::to_string).collect();
        bail!(
            "{hz} Hz is not a polling rate this device takes ({}); polling rate must be one of those",
            list.join(", ")
        );
    }
    Ok(())
}

pub fn run(ctx: &Ctx<'_>, hz: Option<u32>) -> Result<Out> {
    let Some(want) = hz else {
        let d = session::resolve(
            ctx.reg,
            ctx.pid,
            Need::AnyOf(&[Capability::Polling, Capability::Polling2]),
            Intent::Read,
        )?;
        let hz = reading::polling(&d)?;
        return Ok(Out::new(json!({ "hz": hz }), format!("polling: {hz} Hz")));
    };
    let d = session::resolve(
        ctx.reg,
        ctx.pid,
        Need::AnyOf(&[Capability::SetPolling, Capability::SetPolling2]),
        Intent::Write,
    )?;
    validate(&d.def, want)?;
    let gate = WriteGate::new(&d)?;
    let target = gate.set_polling_hz(want)?;
    let got = reading::polling_after_write(&d, target)?;
    let ok = got == target;
    Ok(Out::new(
        json!({ "hz": got, "requested": target, "verified": ok }),
        format!("polling -> {got} Hz  [{}]", verdict(ok)),
    ))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::testing::naga_def;

    #[test]
    fn rates_follow_the_definition() {
        let mut d = naga_def();
        assert_eq!(
            allowed_rates(&d),
            &HIRES,
            "the curated Naga has the hi-res command"
        );
        assert!(validate(&d, 8000).is_ok());
        d.commands.remove("set_polling2");
        assert_eq!(allowed_rates(&d), &LEGACY);
        assert!(validate(&d, 500).is_ok());
        let e = validate(&d, 750).unwrap_err().to_string();
        assert!(e.contains("polling rate"), "{e}");
        assert!(validate(&d, 8000).is_err());
        d.commands.remove("set_polling");
        assert!(allowed_rates(&d).is_empty());
    }
}
