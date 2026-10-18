//! Bare `neuron2`: what is connected, how it is set, and what the command line can do.

use crate::cmd::Ctx;
use crate::out::{Out, pid_hex};
use crate::table::Table;
use n2_data::Capability;
use n2_device::read;

/// A reading, or `-` when the device does not declare it or does not answer.
fn or_dash<T>(v: Option<T>, f: impl FnOnce(T) -> String) -> String {
    v.map_or_else(|| "-".to_string(), f)
}

/// The overview: connected devices with their key settings, then the command groups. Nothing here
/// fails: a bus that cannot be enumerated is reported in a note and the commands still print.
#[must_use]
pub fn run(ctx: &Ctx<'_>) -> Out {
    let mut out = Out::new();
    let mut notes = Vec::new();
    let mut devices = Table::new(&[
        "NAME",
        "CODENAME",
        "PID",
        "CONNECTION",
        "DPI",
        "POLLING",
        "BRIGHTNESS",
        "BATTERY",
        "PROFILE",
    ])
    .title("connected devices")
    .truncate(8)
    .when_empty("No recognized Razer devices found.");
    let profile = n2_settings::active().unwrap_or_else(|| "-".to_string());
    match ctx.reg.connected() {
        Ok(found) => {
            for c in &found {
                let mut row = vec![
                    c.def.name.clone(),
                    c.def.codename.clone(),
                    pid_hex(c.info.pid),
                    c.mode_name().unwrap_or("?").to_string(),
                ];
                match c.open() {
                    Ok(d) => {
                        let dpi = d
                            .def
                            .supports(Capability::Dpi)
                            .then(|| read::dpi(&d).ok())
                            .flatten();
                        let hz = (d.def.supports(Capability::Polling)
                            || d.def.supports(Capability::Polling2))
                        .then(|| read::polling_rate(&d).ok())
                        .flatten();
                        let b = d
                            .def
                            .supports(Capability::Brightness)
                            .then(|| read::brightness_percent(&d).ok())
                            .flatten();
                        let bat = d
                            .def
                            .supports(Capability::Battery)
                            .then(|| read::battery(&d).ok())
                            .flatten();
                        row.push(or_dash(dpi, |(x, y)| {
                            if x == y {
                                x.to_string()
                            } else {
                                format!("{x} x {y}")
                            }
                        }));
                        row.push(or_dash(hz, |h| format!("{h} Hz")));
                        row.push(or_dash(b, |b| format!("{b}%")));
                        row.push(or_dash(bat, |(p, charging)| {
                            format!("{p}%{}", if charging { " +" } else { "" })
                        }));
                    }
                    Err(e) => {
                        notes.push(format!("{}: cannot open: {e:#}", c.def.name));
                        row.extend(std::iter::repeat_n("-".to_string(), 4));
                    }
                }
                row.push(profile.clone());
                devices.push(row);
            }
        }
        Err(e) => notes.push(format!("could not list devices: {e:#}")),
    }
    out.push(devices);
    if let Ok(unknown) = ctx.reg.unknown()
        && !unknown.is_empty()
    {
        out.push(crate::cmd::device::unknown_table(&unknown));
    }
    out.notes("notes", &notes);

    out.push(crate::help::commands_table());
    out
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::testing::{naga_def, naga_phantom};
    use n2_device::Registry;
    use std::sync::Arc;

    #[test]
    fn overview_lists_devices_with_status_and_every_command() {
        let _l = n2_testkit::lock();
        let reg = Registry::from_defs(vec![naga_def()]);
        let _g = n2_testkit::bus(&[Arc::new(naga_phantom())]);
        let s = run(&Ctx {
            reg: &reg,
            pid: None,
        })
        .ascii();
        assert!(s.contains("connected devices"), "{s}");
        assert!(
            s.contains("| Razer Naga V2 Pro | Aria     | 00a7 | wired      | 800 | 1000 Hz | 50%"),
            "{s}"
        );
        for c in ["battery", "dpi", "bind", "profile", "light", "catalogue"] {
            assert!(s.contains(&format!("| {c} ")), "{c}: {s}");
        }
        assert!(!s.contains("| help "), "{s}");
    }
}
