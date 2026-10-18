//! Crash-safe file replacement.
//!
//! [`atomic_write`] writes a uniquely named sibling temp (exclusive-create, 0o600 on Unix), fsyncs
//! it, matches the destination permissions and publishes it over `path`: `rename` on Unix and for
//! first writes, `ReplaceFileW` on Windows when the destination exists (keeps its ACL). A reader
//! sees the complete old or complete new file, never a torn one.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

pub(crate) static TMP_SEQ: AtomicU64 = AtomicU64::new(0);

fn create_restrictive(path: &Path) -> std::io::Result<std::fs::File> {
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    opts.open(path)
}

/// Write `bytes` to `path` atomically. Creates no parent directories.
pub fn atomic_write(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let dir = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let stem = path.file_name().and_then(|n| n.to_str()).unwrap_or("cfg");
    const MAX_ATTEMPTS: u32 = 16;
    let mut tmp = dir.join(format!(".{stem}.{}.0.tmp", std::process::id()));
    let mut last_err = None;
    let mut created = false;
    for _ in 0..MAX_ATTEMPTS {
        let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
        tmp = dir.join(format!(".{stem}.{}.{seq}.tmp", std::process::id()));
        let write = (|| -> std::io::Result<()> {
            let mut f = create_restrictive(&tmp)?;
            f.write_all(bytes)?;
            f.sync_all()
        })();
        match write {
            Ok(()) => {
                created = true;
                break;
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => last_err = Some(e),
            Err(e) => {
                let _ = std::fs::remove_file(&tmp);
                return Err(e);
            }
        }
    }
    if !created {
        return Err(last_err.unwrap_or_else(|| {
            std::io::Error::new(
                std::io::ErrorKind::AlreadyExists,
                "exhausted tmp name attempts",
            )
        }));
    }
    if let Ok(meta) = std::fs::metadata(path) {
        // Best effort: a metadata hiccup must not fail the save.
        let _ = std::fs::set_permissions(&tmp, meta.permissions());
    }
    #[cfg(windows)]
    if path.exists() {
        return windows::publish_replace(&tmp, path);
    }
    match std::fs::rename(&tmp, path) {
        Ok(()) => {
            #[cfg(unix)]
            {
                let _ = std::fs::File::open(dir).and_then(|d| d.sync_all());
            }
            Ok(())
        }
        Err(e) => {
            let _ = std::fs::remove_file(&tmp);
            Err(e)
        }
    }
}

#[cfg(windows)]
mod windows {
    use std::os::windows::ffi::OsStrExt;
    use std::path::Path;
    use std::time::Duration;
    use windows_sys::Win32::Foundation::ERROR_FILE_NOT_FOUND;
    use windows_sys::Win32::Storage::FileSystem::ReplaceFileW;

    const TRANSIENT: [i32; 5] = [5, 32, 1175, 1176, 1177];
    const RETRIES: u32 = 40;

    fn wide(p: &Path) -> Vec<u16> {
        p.as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect()
    }

    fn is_transient(raw: Option<i32>) -> bool {
        raw.is_some_and(|r| TRANSIENT.contains(&r))
    }

    /// Publish `tmp` over existing `dest` with `ReplaceFileW` (carries dest ACL/attributes),
    /// retrying the transient errors indexers and antivirus filters cause.
    pub(in crate::atomic) fn publish_replace(tmp: &Path, dest: &Path) -> std::io::Result<()> {
        let (dest_w, tmp_w) = (wide(dest), wide(tmp));
        let mut last = None;
        for _ in 0..RETRIES {
            // SAFETY: both pointers are NUL-terminated UTF-16 buffers alive for the call; the
            // backup-name, flags and reserved parameters are null/zero as documented.
            let ok = unsafe {
                ReplaceFileW(
                    dest_w.as_ptr(),
                    tmp_w.as_ptr(),
                    std::ptr::null(),
                    0,
                    std::ptr::null(),
                    std::ptr::null(),
                )
            };
            if ok != 0 {
                return Ok(());
            }
            let err = std::io::Error::last_os_error();
            let raw = err.raw_os_error();
            if raw == Some(ERROR_FILE_NOT_FOUND as i32) {
                // Destination vanished: nothing to preserve, a plain rename finishes the job.
                match std::fs::rename(tmp, dest) {
                    Ok(()) => return Ok(()),
                    Err(e) if is_transient(e.raw_os_error()) => last = Some(e),
                    Err(e) => return Err(e),
                }
            } else if is_transient(raw) {
                last = Some(err);
            } else {
                // 1176/1177 may have removed the destination already: keep the replacement then.
                if !matches!(raw, Some(1176 | 1177)) {
                    let _ = std::fs::remove_file(tmp);
                }
                return Err(err);
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        Err(last.unwrap_or_else(|| std::io::Error::other("ReplaceFileW retries exhausted")))
    }
}

/// Number of generational backup slots for a damaged file (`.bad`, `.bad.1` .. `.bad.8`).
const BAD_SLOTS: usize = 9;

/// `cfg.toml` -> `cfg.toml.bad` (append, never replace the extension).
#[must_use]
pub fn bad_path(path: &Path, slot: usize) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(".bad");
    if slot > 0 {
        name.push(format!(".{slot}"));
    }
    path.with_file_name(name)
}

/// Preserve `bytes` in the first free backup slot, or do nothing when an identical backup already
/// exists. Never overwrites a slot holding different content. Falls back to the OS temp dir when
/// the sibling cannot be written; failure is reported, never fatal.
pub fn backup_degraded(path: &Path, bytes: &[u8]) {
    for slot in 0..BAD_SLOTS {
        let p = bad_path(path, slot);
        match std::fs::read(&p) {
            Ok(existing) if existing == bytes => return,
            #[allow(clippy::match_same_arms)]
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                if atomic_write(&p, bytes).is_ok() {
                    return;
                }
                break;
            }
            Err(_) => {} // occupied but unreadable: unknown, leave it alone
        }
    }
    let stem = path.file_name().and_then(|n| n.to_str()).unwrap_or("cfg");
    let tmp = std::env::temp_dir().join(format!("neuron2.{stem}.{}.bad", std::process::id()));
    if atomic_write(&tmp, bytes).is_err() {
        eprintln!("neuron2: could not preserve a copy of the damaged {stem}");
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn first_write_then_overwrites_land() {
        let tmp = n2_testkit::TempDir::new("over");
        let d = tmp.path().to_path_buf();
        let p = d.join("cfg.toml");
        for i in 0..3u8 {
            atomic_write(&p, format!("v{i}").as_bytes()).unwrap();
            assert_eq!(std::fs::read_to_string(&p).unwrap(), format!("v{i}"));
        }
        let strays = std::fs::read_dir(&d)
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().ends_with(".tmp"))
            .count();
        assert_eq!(strays, 0, "no temp files left behind");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn missing_parent_is_an_error_and_leaves_nothing() {
        let tmp = n2_testkit::TempDir::new("noparent");
        let d = tmp.path().to_path_buf();
        let p = d.join("nope").join("cfg.toml");
        assert!(atomic_write(&p, b"x").is_err());
        assert!(!p.exists());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn concurrent_writers_never_tear() {
        let tmp = n2_testkit::TempDir::new("race");
        let d = tmp.path().to_path_buf();
        let p = d.join("cfg");
        atomic_write(&p, &[b'a'; 4096]).unwrap();
        let handles: Vec<_> = (0..4u8)
            .map(|t| {
                let p = p.clone();
                std::thread::spawn(move || {
                    for _ in 0..20 {
                        let _ = atomic_write(&p, &[b'a' + t; 4096]);
                        if let Ok(got) = std::fs::read(&p) {
                            assert!(
                                got.len() == 4096 && got.iter().all(|b| *b == got[0]),
                                "torn read"
                            );
                        }
                    }
                })
            })
            .collect();
        for h in handles {
            h.join().unwrap();
        }
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn damaged_bytes_are_kept_once_per_content_and_slots_never_overwrite() {
        let tmp = n2_testkit::TempDir::new("bad");
        let d = tmp.path().to_path_buf();
        let p = d.join("cfg.toml");
        assert_eq!(bad_path(&p, 0), d.join("cfg.toml.bad"));
        assert_eq!(bad_path(&p, 2), d.join("cfg.toml.bad.2"));
        for _ in 0..3 {
            backup_degraded(&p, b"dpi = \"x\"");
        }
        assert!(bad_path(&p, 0).exists() && !bad_path(&p, 1).exists());
        backup_degraded(&p, b"dpi = \"y\"");
        assert_eq!(
            std::fs::read_to_string(bad_path(&p, 0)).unwrap(),
            "dpi = \"x\""
        );
        assert_eq!(
            std::fs::read_to_string(bad_path(&p, 1)).unwrap(),
            "dpi = \"y\""
        );
        let _ = std::fs::remove_dir_all(&d);
    }
}
