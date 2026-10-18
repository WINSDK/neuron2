//! Snapshot of a device's button table, taken before bindings are rewritten so any write can be
//! undone. Raw 7-byte records are stored (as hex), not the interpreted bindings, so records this
//! crate does not model (macros, layers set by other software) round-trip too.

use anyhow::{Context, Result, bail};
use n2_bindings::{ApplyOutcome, Button, read_record};
use n2_data::Store;
use n2_device::Device;
use n2_writes::{ButtonRecord, WriteGate};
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
    /// Which profile slot was read (0 = direct/volatile, 1..5 onboard).
    pub slot: u8,
    pub buttons: Vec<BackupButton>,
}

fn to_hex(r: [u8; 7]) -> String {
    use std::fmt::Write;
    r.iter().fold(String::new(), |mut s, b| {
        let _ = write!(s, "{b:02x}");
        s
    })
}

fn from_hex(s: &str) -> Option<[u8; 7]> {
    if s.len() != 14 || !s.is_ascii() {
        return None;
    }
    let mut out = [0u8; 7];
    for (i, o) in out.iter_mut().enumerate() {
        *o = u8::from_str_radix(&s[i * 2..i * 2 + 2], 16).ok()?;
    }
    Some(out)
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
    pub fn capture(device: &Device, slot: u8, unix_time: u64) -> Result<Backup> {
        let mut buttons = Vec::new();
        for spec in &device.def.buttons {
            let rec = read_record(device, slot, Button(spec.id))
                .with_context(|| format!("backing up button {}", spec.id))?;
            buttons.push(BackupButton {
                id: spec.id,
                record: to_hex(rec.0),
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
            slot,
            buttons,
        })
    }

    #[must_use]
    pub fn filename(&self) -> String {
        format!("buttons-{:04x}-{}.toml", self.pid, self.unix_time)
    }

    pub fn to_toml(&self) -> Result<String> {
        toml::to_string_pretty(self).context("serialising backup")
    }

    pub fn from_toml(text: &str) -> Result<Backup> {
        let b: Backup = toml::from_str(text).context("parsing backup")?;
        if let Some(bad) = b.buttons.iter().find(|x| from_hex(&x.record).is_none()) {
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
        std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
        let path = dir.join(self.filename());
        n2_fs::atomic_write(&path, self.to_toml()?.as_bytes())
            .with_context(|| format!("writing {}", path.display()))?;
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

    /// Write the saved records back through `gate`, verified by the gate. The backup must be
    /// for the same device (pid).
    pub fn restore(&self, gate: &WriteGate<'_>, store: Store) -> Result<ApplyOutcome> {
        let dev = gate.device();
        if dev.pid != self.pid {
            bail!(
                "backup is for pid {:#06x}, the open device is {:#06x}",
                self.pid,
                dev.pid
            );
        }
        let mut outcome = ApplyOutcome::default();
        for b in &self.buttons {
            let Some(rec) = from_hex(&b.record) else {
                outcome
                    .failed
                    .push((Button(b.id), format!("malformed record '{}'", b.record)));
                continue;
            };
            match gate.write_button(b.id, ButtonRecord(rec), store) {
                Ok(()) => outcome.written.push(Button(b.id)),
                Err(e) => outcome.failed.push((Button(b.id), format!("{e:#}"))),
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
        let dir = std::env::temp_dir().join(format!("n2-backup-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let b = sample();
        let path = b.save_in(&dir).unwrap();
        std::fs::write(dir.join("notes.txt"), "x").unwrap();
        assert_eq!(Backup::list(&dir), vec![path.clone()]);
        assert_eq!(Backup::load(&path).unwrap(), b);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
