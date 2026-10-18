use crate::{Loaded, Profile};
use n2_bindings::BindingSet;
use n2_data::{Capability, Store};
use n2_device::{Device, read};

fn warn(w: &mut Vec<String>, what: &str, e: &anyhow::Error) {
    w.push(format!("{what}: could not read ({e:#})"));
}

impl Profile {
    /// Read the device's current DPI, DPI stages, polling rate, brightness and button bindings
    /// into a profile. Reads are ungated. A setting the device lacks, or whose read fails, is left
    /// unset and named in [`Loaded::warnings`]. Lighting looks cannot be read back, so `look` is
    /// never captured. Buttons are read from the volatile direct profile (slot 0).
    pub fn capture(device: &Device, name: &str) -> Loaded {
        let def = &device.def;
        let mut p = Profile::new(name);
        let mut w = Vec::new();

        if def.supports(Capability::DpiStages) {
            match read::dpi_stages(device, Store::Volatile) {
                Ok(t) => {
                    p.dpi_stages = t.stages.iter().map(|s| s.x).collect();
                    p.dpi = t
                        .active
                        .and_then(|a| t.stages.get(usize::from(a)))
                        .map(|s| s.x);
                }
                Err(e) => warn(&mut w, "dpi stages", &e),
            }
        }
        // The active stage already says what the current DPI is; read it directly only without one.
        if p.dpi.is_none() && def.supports(Capability::Dpi) {
            match read::dpi(device) {
                Ok((x, _)) => p.dpi = Some(x),
                Err(e) => warn(&mut w, "dpi", &e),
            }
        }
        let hires = def
            .supports(Capability::Polling2)
            .then(|| read::polling_hz_hires(device))
            .flatten();
        if hires.is_some() {
            p.polling_hz = hires;
        } else if def.supports(Capability::Polling) {
            match read::polling_hz(device) {
                Ok(0) => w.push("polling: device reported an unusable divisor".into()),
                Ok(hz) => p.polling_hz = Some(hz),
                Err(e) => warn(&mut w, "polling", &e),
            }
        }
        if def.supports(Capability::Brightness) {
            match read::brightness_percent(device) {
                Ok(b) => p.brightness = Some(b),
                Err(e) => warn(&mut w, "brightness", &e),
            }
        }
        if def.supports(Capability::ButtonFunction) && !def.buttons.is_empty() {
            match BindingSet::capture(device, 0) {
                Ok((set, notes)) => {
                    w.extend(notes);
                    p.bindings = Some(set);
                }
                Err(e) => warn(&mut w, "buttons", &e),
            }
        }
        Loaded {
            profile: p,
            warnings: w,
        }
    }
}
