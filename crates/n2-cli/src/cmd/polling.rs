//! `polling`: the report rate in Hz.

use crate::cmd::Ctx;
use crate::out::{Change, Out, change_table};
use crate::table::Table;
use anyhow::{Result, bail};
use n2_data::{Capability, DeviceDef, ErrorKind, Subject};
use n2_device::WriteGate;
use n2_device::read;
use n2_device::writes::payload::{HIRES_POLLING_HZ as HIRES, LEGACY_POLLING_HZ as LEGACY};
use n2_device::{Intent, Need};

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
        bail!(ErrorKind::BadInput(Subject::PollingRate).error(format!("{hz} Hz is not a polling rate this device takes ({}); polling rate must be one of those", list.join(", "))));
    }
    Ok(())
}

pub fn run(ctx: &Ctx<'_>, hz: Option<u32>) -> Result<Out> {
    let Some(want) = hz else {
        let d = ctx.reg.resolve(
            ctx.pid,
            Need::AnyOf(&[Capability::Polling, Capability::Polling2]),
            Intent::Read,
        )?;
        let hz = read::polling_rate(&d)?;
        let mut t = Table::new(&["RATE"]).title("polling").right(0);
        t.push([format!("{hz} Hz")]);
        return Ok(Out::one(t));
    };
    let d = ctx.reg.resolve(
        ctx.pid,
        Need::AnyOf(&[Capability::SetPolling, Capability::SetPolling2]),
        Intent::Write,
    )?;
    validate(&d.def, want)?;
    let was = read::polling_rate(&d).ok();
    let gate = WriteGate::new(&d)?;
    // The gate reads the rate back from the getter it wrote through (and fails if it differs).
    let got = gate.set_polling_hz(want)?;
    let ok = got == want;
    Ok(Out::one(change_table(
        "polling",
        &[Change::new(
            "polling",
            was.map(|w| format!("{w} Hz")),
            format!("{want} Hz"),
            format!("{got} Hz"),
            ok,
        )],
    )))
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
