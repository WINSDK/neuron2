use crate::bindings::BindingSet;
use crate::profile::{Loaded, Profile};
use n2_data::{ButtonSlot, Capability, Store};
use n2_device::{Device, read};

fn warn(w: &mut Vec<String>, what: &str, e: &anyhow::Error) {
    w.push(format!("{what}: could not read ({e:#})"));
}

impl Profile {
    /// Read the device's DPI, DPI stages, polling rate, brightness and button bindings into a
    /// profile. Reads are ungated. A setting the device lacks, or whose read fails, is left unset
    /// and named in [`Loaded::warnings`]. Lighting looks cannot be read back, so `look` is never
    /// captured.
    ///
    /// `store` is the plane captured, and becomes the profile's `persist`: `Persist` reads what
    /// the device keeps onboard (what survives a replug), `Volatile` the live session state. DPI,
    /// stages and matrix brightness are kept per plane; polling has one value. Buttons are read
    /// from the slot a write on that plane lands in last: the live direct profile for `Volatile`,
    /// the device's persist slot ([`read::button_persist_slot`], its active onboard profile) for
    /// `Persist`, so a persisted apply captures back what it wrote.
    pub fn capture(device: &Device, name: &str, store: Store) -> Loaded {
        let def = &device.def;
        let mut p = Profile::new(name);
        p.persist = store.is_persist();
        let mut w = Vec::new();

        if def.supports(Capability::DpiStages) {
            match read::dpi_stages(device, store) {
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
            match read::dpi_in(device, store) {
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
            match read::brightness_percent_in(device, store) {
                Ok(b) => p.brightness = Some(b),
                Err(e) => warn(&mut w, "brightness", &e),
            }
        }
        if def.supports(Capability::ButtonFunction) && !def.buttons.is_empty() {
            let slot = match store {
                Store::Volatile => Ok(ButtonSlot::Direct),
                Store::Persist => read::button_persist_slot(device),
            };
            match slot.and_then(|s| BindingSet::capture(device, s)) {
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
