//! Device reads for the commands. Decoding lives in `n2_device::read`; this adds the small
//! policy on top (which polling getter to trust, which stage plane to show).

use anyhow::{Result, bail};
use n2_data::ErrorKind;
use n2_data::Store;
use n2_device::Device;
use n2_device::read::{self, DpiTable};

pub use read::{brightness_percent, device_mode, dpi, dpi_in, firmware};

/// `(percent, charging)`; a missing charging getter reads as not charging.
pub fn battery(d: &Device) -> Result<(u8, bool)> {
    let pct = read::battery_percent(d)?;
    let charging = if d.def.has_command("charging_status") {
        read::charging(d).unwrap_or(false)
    } else {
        false
    };
    Ok((pct, charging))
}

/// The stage list and active stage as the device reports them from `store`'s plane.
pub fn stages(d: &Device, store: Store) -> Result<DpiTable> {
    read::dpi_stages(d, store)
}

/// Polling in Hz: the hi-res getter when the device has it and reports a known code, else the
/// legacy divisor.
pub fn polling(d: &Device) -> Result<u32> {
    if let Some(hz) = read::polling_hz_hires(d) {
        return Ok(hz);
    }
    if !d.def.has_command("polling_rate") {
        bail!(ErrorKind::Unsupported.error(format!(
            "device '{}' cannot report its polling rate",
            d.def.name
        )));
    }
    read::polling_hz(d)
}

/// Polling read back from the getter the writer used for `hz`: the legacy divisor for tiers up to
/// 1000 Hz on a device that has it, the hi-res getter otherwise. (A device may keep the two
/// getters separately, so the one the write went through is the one that must agree.)
pub fn polling_after_write(d: &Device, hz: u32) -> Result<u32> {
    if hz <= 1000 && d.def.has_command("polling_rate") && d.def.has_command("set_polling") {
        return read::polling_hz(d);
    }
    match read::polling_hz_hires(d) {
        Some(h) => Ok(h),
        None => bail!("the hi-res polling getter did not answer"),
    }
}
