//! Snapshot of a device's button table, taken before bindings are rewritten so any write can be
//! undone. Raw 7-byte records are stored (as hex), not the interpreted bindings, so records this
//! crate does not model (macros, layers set by other software) round-trip too.

use crate::bindings::{ApplyOutcome, Button, read_record};
use anyhow::{Context, Result, bail, ensure};
use n2_data::{ButtonSlot, ErrorKind, Subject};
use n2_device::{ButtonRecord, Device, WriteGate};
use n2_wire::hex::{from_hex, to_hex};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, PartialEq, Serialize, Deserialize)]
pub struct BackupButton {
    pub id: u8,
    /// 7 bytes, 14 lowercase hex digits.
    pub record: String,
}

#[derive(Debug, PartialEq, Serialize, Deserialize)]
pub struct Backup {
    pub device: String,
    pub pid: u16,
    /// Seconds since the Unix epoch.
    pub unix_time: u64,
    /// Which profile slot was read (0 = direct/volatile, 1..5 onboard): `ButtonSlot::byte`, kept
    /// as the number in the file.
    pub slot: u8,
    pub buttons: Vec<BackupButton>,
}

/// A stored record: exactly 7 bytes as 14 hex digits.
fn record_from_hex(s: &str) -> Option<[u8; 7]> {
    from_hex(s)?.try_into().ok()
}

#[must_use]
pub fn now_unix() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

impl Backup {
    /// Read every button the definition lists from `slot`. Fails on the first unreadable button:
    /// a partial backup would be worse than none.
    pub fn capture(device: &Device, slot: ButtonSlot, unix_time: u64) -> Result<Backup> {
        let mut buttons = Vec::new();
        for spec in &device.def.buttons {
            let rec = read_record(device, slot, Button(spec.id))
                .with_context(|| format!("backing up button {}", spec.id))?;
            buttons.push(BackupButton {
                id: spec.id,
                record: to_hex(rec),
            });
        }
        if buttons.is_empty() {
            bail!(
                "{} lists no reassignable buttons; nothing to back up",
                device.def.name
            );
        }
        Ok(Backup {
            device: device.def.name.clone(),
            pid: device.pid,
            unix_time,
            slot: slot.byte(),
            buttons,
        })
    }

    /// `buttons-<pid>-<time>.toml` for the live profile, `buttons-<pid>-<time>-slot<N>.toml` for
    /// onboard slot N (a persisted apply backs up both, taken at the same second).
    #[must_use]
    pub fn filename(&self) -> String {
        if self.slot == 0 {
            format!("buttons-{:04x}-{}.toml", self.pid, self.unix_time)
        } else {
            format!(
                "buttons-{:04x}-{}-slot{}.toml",
                self.pid, self.unix_time, self.slot
            )
        }
    }

    /// The button profile this backup was read from, and is restored into.
    pub fn button_slot(&self) -> Result<ButtonSlot> {
        ButtonSlot::from_byte(self.slot).with_context(|| {
            ErrorKind::BadInput(Subject::Button).error(format!(
                "backup names button profile slot {}, which does not exist (0 live, 1..=5 onboard)",
                self.slot
            ))
        })
    }

    pub fn to_toml(&self) -> Result<String> {
        toml::to_string_pretty(self).context("serialising backup")
    }

    pub fn from_toml(text: &str) -> Result<Backup> {
        let b: Backup = toml::from_str(text).context("parsing backup")?;
        if let Some(bad) = b
            .buttons
            .iter()
            .find(|x| record_from_hex(&x.record).is_none())
        {
            bail!(
                "backup button {} has a malformed record '{}'",
                bad.id,
                bad.record
            );
        }
        Ok(b)
    }

    /// Write into `dir` (created if needed); returns the file.
    pub fn save_in(&self, dir: &Path) -> Result<PathBuf> {
        let path = dir.join(self.filename());
        crate::store::save_file(dir, &path, self.to_toml()?.as_bytes())?;
        Ok(path)
    }

    pub fn load(path: &Path) -> Result<Backup> {
        let text =
            std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
        Self::from_toml(&text).with_context(|| path.display().to_string())
    }

    /// Backup files in `dir`, oldest first by name (names embed pid and time).
    #[must_use]
    pub fn list(dir: &Path) -> Vec<PathBuf> {
        let Ok(rd) = std::fs::read_dir(dir) else {
            return Vec::new();
        };
        let mut v: Vec<PathBuf> = rd
            .filter_map(Result::ok)
            .map(|e| e.path())
            .filter(|p| {
                p.file_name().and_then(|n| n.to_str()).is_some_and(|n| {
                    n.starts_with("buttons-")
                        && Path::new(n).extension().is_some_and(|e| e == "toml")
                })
            })
            .collect();
        v.sort();
        v
    }

    /// Write the saved records back through `gate` into the slot they were read from
    /// ([`Backup::slot`]: a live-profile backup restores the live profile, an onboard one that
    /// onboard slot), each verified by the gate on that slot. The backup must be for the same
    /// device (pid), and its slot one the device declares; both are checked before any write.
    pub fn restore(&self, gate: &WriteGate<'_>) -> Result<ApplyOutcome> {
        let dev = gate.device();
        if dev.pid != self.pid {
            bail!(
                "backup is for pid {:#06x}, the open device is {:#06x}",
                self.pid,
                dev.pid
            );
        }
        let slot = self.button_slot()?;
        ensure!(
            dev.def.has_button_slot(slot),
            ErrorKind::BadInput(Subject::Button).error(format!(
                "backup is of the {slot}, which '{}' does not have",
                dev.def.name
            ))
        );
        let mut outcome = ApplyOutcome {
            slots: vec![slot],
            ..ApplyOutcome::default()
        };
        for b in &self.buttons {
            let Some(rec) = record_from_hex(&b.record) else {
                outcome.failed.push((
                    Button(b.id),
                    anyhow::anyhow!("malformed record '{}'", b.record),
                ));
                continue;
            };
            match gate.write_button(b.id, ButtonRecord(rec), slot) {
                Ok(()) => outcome.written.push(Button(b.id)),
                Err(e) => outcome.failed.push((Button(b.id), e)),
            }
        }
        Ok(outcome)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    fn sample() -> Backup {
        Backup {
            device: "Test Mouse".into(),
            pid: 0xa7,
            unix_time: 1_700_000_000,
            slot: 0,
            buttons: vec![
                BackupButton {
                    id: 5,
                    record: "02010 01e000000".replace(' ', ""),
                },
                BackupButton {
                    id: 6,
                    record: to_hex([2, 2, 3, 0x16, 0, 0, 0]),
                },
            ],
        }
    }

    #[test]
    fn toml_round_trip_and_name() {
        let b = sample();
        assert_eq!(Backup::from_toml(&b.to_toml().unwrap()).unwrap(), b);
        assert_eq!(b.filename(), "buttons-00a7-1700000000.toml");
        let onboard = Backup { slot: 2, ..b };
        assert_eq!(onboard.filename(), "buttons-00a7-1700000000-slot2.toml");
        assert_eq!(onboard.button_slot().unwrap(), ButtonSlot::Onboard(2));
        let bad = Backup { slot: 7, ..onboard };
        assert_eq!(
            n2_data::kind_of(&bad.button_slot().unwrap_err()),
            Some(ErrorKind::BadInput(Subject::Button))
        );
    }

    #[test]
    fn malformed_record_is_refused_on_load() {
        for bad in [
            "nothex",
            "0201001e00000",
            "0201001e0000000",
            "é201001e00000",
        ] {
            let mut b = sample();
            b.buttons[0].record = bad.into();
            assert!(Backup::from_toml(&b.to_toml().unwrap()).is_err(), "{bad}");
        }
    }

    #[test]
    fn save_list_load() {
        let tmp = n2_testkit::TempDir::new("backup");
        let dir = tmp.path().join("b");
        let b = sample();
        let path = b.save_in(&dir).unwrap();
        std::fs::write(dir.join("notes.txt"), "x").unwrap();
        assert_eq!(Backup::list(&dir), vec![path.clone()]);
        assert_eq!(Backup::load(&path).unwrap(), b);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
