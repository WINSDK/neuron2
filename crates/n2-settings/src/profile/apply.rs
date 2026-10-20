use crate::profile::Profile;
use crate::profile::backup::{Backup, now_unix};
use anyhow::{Result, bail};
use n2_data::{ButtonSlot, DpiStage, ErrorKind, Store, Subject};
use n2_device::{Device, WriteGate};
use std::fmt;
use std::path::PathBuf;

/// Knobs for [`Profile::apply`].
#[derive(Default)]
pub struct ApplyOptions {
    /// Write mouse-button and DPI-step bindings even though their encodings are not
    /// hardware-confirmed.
    pub allow_unverified: bool,
    /// When set and the profile carries bindings, the device's current button table is saved here
    /// first, one file per button slot about to be written (the live profile, and the onboard slot
    /// on a persisted apply); if a backup cannot be made the bindings are NOT written.
    pub backup_dir: Option<PathBuf>,
}

/// What an apply did.
#[derive(Default)]
pub struct ApplyReport {
    /// One line per write that landed (and was verified by the gate). A button line names the
    /// slots it was written to (`button 64 = ctrl+s (live profile + onboard slot 1)`).
    pub applied: Vec<String>,
    /// `(field, reason)` for everything that did not land.
    pub skipped: Vec<(String, String)>,
    /// Where the pre-write button backups went: one per slot about to be written, in write order.
    pub backups: Vec<(ButtonSlot, PathBuf)>,
    /// The button slots the bindings were written to (empty when no binding was attempted).
    pub button_slots: Vec<ButtonSlot>,
}

impl ApplyReport {
    /// Nothing was skipped.
    #[must_use]
    pub fn is_complete(&self) -> bool {
        self.skipped.is_empty()
    }
}

impl fmt::Display for ApplyReport {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.applied.is_empty() && self.skipped.is_empty() {
            return f.write_str("nothing to apply");
        }
        let mut first = true;
        let mut line = |f: &mut fmt::Formatter<'_>, s: String| {
            if !first {
                let _ = f.write_str("\n");
            }
            first = false;
            f.write_str(&s)
        };
        for a in &self.applied {
            line(f, format!("applied: {a}"))?;
        }
        for (k, why) in &self.skipped {
            line(f, format!("skipped {k}: {why}"))?;
        }
        Ok(())
    }
}

impl Profile {
    /// Write every set field to `device` through the gate. Range problems fail up front, before
    /// any write. After that, fields are independent: one that the device lacks, or whose write
    /// fails, is reported in [`ApplyReport::skipped`] and the rest still go.
    pub fn apply(&self, device: &Device, opts: &ApplyOptions) -> Result<ApplyReport> {
        let issues = self.range_issues();
        if !issues.is_empty() {
            bail!(ErrorKind::BadInput(Subject::Profile).error(format!(
                "profile '{}' is invalid: {}",
                self.name,
                issues.join("; ")
            )));
        }
        let gate = WriteGate::new(device)?;
        let store = self.store();
        let gaps = self.device_gaps(&device.def);
        let gap_fields: Vec<&str> = gaps.iter().map(|(f, _)| *f).collect();
        let mut r = ApplyReport::default();
        r.skipped.extend(
            gaps.into_iter()
                .map(|(field, why)| (field.to_string(), why)),
        );
        let ok = |field: &str| !gap_fields.contains(&field);
        let note = |res: Result<String>, field: &str, r: &mut ApplyReport| match res {
            Ok(line) => r.applied.push(line),
            Err(e) => r.skipped.push((field.to_string(), format!("{e:#}"))),
        };

        if !self.dpi_stages.is_empty() {
            if ok("dpi_stages") {
                let stages: Vec<DpiStage> = self
                    .dpi_stages
                    .iter()
                    .map(|&v| DpiStage::symmetric(v))
                    .collect();
                let active = self
                    .dpi
                    .and_then(|d| self.dpi_stages.iter().position(|&s| s == d))
                    .unwrap_or(0);
                let res = gate
                    .set_dpi_stages(&stages, active as u8, store)
                    .map(|()| format!("dpi stages {} active {active}", join(&self.dpi_stages)));
                note(res, "dpi_stages", &mut r);
            }
        } else if let Some(d) = self.dpi.filter(|_| ok("dpi")) {
            note(
                gate.set_dpi(d, d, store).map(|()| format!("dpi {d}")),
                "dpi",
                &mut r,
            );
        }
        if let Some(h) = self.polling_hz.filter(|_| ok("polling_hz")) {
            note(
                gate.set_polling_hz(h)
                    .map(|got| format!("polling {got} Hz")),
                "polling_hz",
                &mut r,
            );
        }
        if let Some(b) = self.brightness.filter(|_| ok("brightness")) {
            note(
                gate.set_brightness(b, store)
                    .map(|()| format!("brightness {b}%")),
                "brightness",
                &mut r,
            );
        }
        if let Some(l) = self.look.as_ref().filter(|_| ok("look")) {
            let res = l.apply(&gate, store).map(|got| {
                let what = if l.keys.is_empty() {
                    "static colour"
                } else {
                    "per-key look"
                };
                let mut s = format!("{what} {}", crate::profile::model::look_text(l));
                if store.is_persist() && !got.store.is_persist() {
                    s.push_str(" (live only; this look cannot be persisted on this device)");
                }
                s
            });
            note(res, "look", &mut r);
        }
        if let Some(set) = self
            .bindings
            .as_ref()
            .filter(|b| !b.is_empty() && ok("bindings"))
        {
            self.apply_bindings(&gate, set, store, opts, &mut r);
        }
        Ok(r)
    }

    fn apply_bindings(
        &self,
        gate: &WriteGate<'_>,
        set: &crate::bindings::BindingSet,
        store: Store,
        opts: &ApplyOptions,
        r: &mut ApplyReport,
    ) {
        // Where the bindings go, resolved before the backup and before any write: a persisted
        // apply that has no onboard slot to target writes no binding at all.
        let slots = match set
            .validate(&gate.device().def)
            .and_then(|()| set.check_unverified(opts.allow_unverified))
            .and_then(|()| gate.button_slots(store))
        {
            Ok(s) => s,
            Err(e) => {
                r.skipped.push(("bindings".into(), format!("{e:#}")));
                return;
            }
        };
        if let Some(dir) = &opts.backup_dir {
            let now = now_unix();
            for &slot in &slots {
                let saved = Backup::capture(gate.device(), slot, now).and_then(|b| b.save_in(dir));
                match saved {
                    Ok(p) => r.backups.push((slot, p)),
                    Err(e) => {
                        r.skipped.push((
                            "bindings".into(),
                            format!(
                                "not written: could not back up the {slot} button table first ({e:#})"
                            ),
                        ));
                        return;
                    }
                }
            }
        }
        match set.apply_in(gate, &slots, opts.allow_unverified) {
            Ok(out) => {
                r.button_slots.clone_from(&out.slots);
                let label = crate::bindings::slots_label(&out.slots);
                for b in &out.written {
                    if let Some(o) = set.get(*b) {
                        r.applied.push(format!("button {b} = {o} ({label})"));
                    }
                }
                for (b, why) in out.failed {
                    r.skipped.push((format!("bind.{b}"), format!("{why:#}")));
                }
            }
            Err(e) => r.skipped.push(("bindings".into(), format!("{e:#}"))),
        }
    }
}

fn join(v: &[u16]) -> String {
    v.iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("/")
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn report_text() {
        let mut r = ApplyReport::default();
        assert_eq!(r.to_string(), "nothing to apply");
        r.applied.push("dpi 800".into());
        r.skipped.push(("look".into(), "no lighting".into()));
        assert_eq!(r.to_string(), "applied: dpi 800\nskipped look: no lighting");
        assert!(!r.is_complete());
    }
}
