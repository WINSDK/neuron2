use crate::profile::Profile;
use crate::profile::backup::{Backup, now_unix};
use anyhow::{Result, bail};
use n2_data::{DeviceDef, DpiStage, ErrorKind, Store, Subject};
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
    /// first; if the backup cannot be made the bindings are NOT written.
    pub backup_dir: Option<PathBuf>,
}

/// What an apply did.
#[derive(Default)]
pub struct ApplyReport {
    /// One line per write that landed (and was verified by the gate).
    pub applied: Vec<String>,
    /// `(field, reason)` for everything that did not land.
    pub skipped: Vec<(String, String)>,
    /// Where the pre-write button backup went, if one was taken.
    pub backup: Option<PathBuf>,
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
    /// What [`apply`](Self::apply) would do on `def`, without touching hardware. Errs on range
    /// problems; capability gaps are listed as skips.
    pub fn plan(&self, def: &DeviceDef) -> Result<ApplyReport> {
        let issues = self.range_issues();
        if !issues.is_empty() {
            bail!(ErrorKind::BadInput(Subject::Profile).error(format!(
                "profile '{}' is invalid: {}",
                self.name,
                issues.join("; ")
            )));
        }
        let gaps = self.device_gaps(def);
        let gap = |field: &str| gaps.iter().any(|(f, _)| *f == field);
        let mut r = ApplyReport::default();
        let store = if self.persist { "onboard" } else { "volatile" };
        if !self.dpi_stages.is_empty() {
            if !gap("dpi_stages") {
                r.applied
                    .push(format!("dpi stages {} ({store})", join(&self.dpi_stages)));
            }
        } else if let Some(d) = self.dpi.filter(|_| !gap("dpi")) {
            r.applied.push(format!("dpi {d} ({store})"));
        }
        if let Some(h) = self.polling_hz.filter(|_| !gap("polling_hz")) {
            r.applied.push(format!("polling {h} Hz"));
        }
        if let Some(b) = self.brightness.filter(|_| !gap("brightness")) {
            r.applied.push(format!("brightness {b}% ({store})"));
        }
        if let Some(l) = self.look.as_ref().filter(|_| !gap("look")) {
            if let Some(c) = l.colour {
                r.applied
                    .push(format!("static colour {} ({store})", c.to_hex()));
            }
            if !l.keys.is_empty() {
                r.applied.push(format!("{} per-key colours", l.keys.len()));
            }
        }
        if let Some(b) = self
            .bindings
            .as_ref()
            .filter(|b| !b.is_empty() && !gap("bindings"))
        {
            for (button, out) in &b.binds {
                r.applied.push(format!("button {button} = {out} ({store})"));
            }
        }
        for (field, why) in gaps {
            r.skipped.push((field.into(), why));
        }
        Ok(r)
    }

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
        let store = Store::from_persist(self.persist);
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
                if store.is_persist() && !got.persisted {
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
        if let Some(dir) = &opts.backup_dir {
            let saved = Backup::capture(gate.device(), 0, now_unix()).and_then(|b| b.save_in(dir));
            match saved {
                Ok(p) => r.backup = Some(p),
                Err(e) => {
                    r.skipped.push((
                        "bindings".into(),
                        format!("not written: could not back up the button table first ({e:#})"),
                    ));
                    return;
                }
            }
        }
        match set.apply(gate, store, opts.allow_unverified) {
            Ok(out) => {
                for b in &out.written {
                    if let Some(o) = set.get(*b) {
                        r.applied.push(format!("button {b} = {o}"));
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
    use crate::profile::model::tests::{full_def, sample};

    #[test]
    fn plan_lists_every_write_without_a_device() {
        let r = sample().plan(&full_def()).unwrap();
        assert_eq!(
            r.applied,
            [
                "dpi stages 800/1600 (onboard)",
                "polling 1000 Hz",
                "brightness 40% (onboard)",
                "static colour #ff0000 (onboard)",
                "button 5 = ctrl+s (onboard)",
            ]
        );
        assert!(r.is_complete(), "{r}");
    }

    #[test]
    fn plan_skips_what_the_device_lacks() {
        let mut d = full_def();
        d.commands.remove("set_brightness");
        d.buttons.clear();
        let r = sample().plan(&d).unwrap();
        let skipped: Vec<&str> = r.skipped.iter().map(|s| s.0.as_str()).collect();
        assert!(
            skipped.contains(&"brightness") && skipped.contains(&"bindings"),
            "{skipped:?}"
        );
        assert!(
            !r.applied
                .iter()
                .any(|a| a.starts_with("brightness") || a.starts_with("button"))
        );
    }

    #[test]
    fn plan_refuses_bad_ranges_and_lists_per_key_looks() {
        let mut p = sample();
        p.dpi = Some(1);
        assert!(p.plan(&full_def()).is_err());
        let mut p = sample();
        p.look.as_mut().unwrap().keys.insert(0, n2_data::Rgb::WHITE);
        let r = p.plan(&full_def()).unwrap();
        assert!(r.applied.iter().any(|s| s == "1 per-key colours"), "{r}");
    }

    #[test]
    fn single_dpi_when_no_stage_list() {
        let mut p = Profile::new("x");
        p.dpi = Some(1200);
        assert_eq!(
            p.plan(&full_def()).unwrap().applied,
            ["dpi 1200 (volatile)"]
        );
    }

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
