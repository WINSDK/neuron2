//! Linux HID transport via `/dev/hidrawN` (`libc::ioctl`), enumerated from `/sys/class/hidraw/`.
//! This is the only place libc is used.
//!
//! ## Windows exposes one path per collection; Linux one node per interface
//! `/dev/hidrawN` is one node per HID INTERFACE, which can carry several top-level collections.
//! This backend parses the interface report descriptor ([`crate::hid_descriptor`]) and emits one
//! [`HidDeviceInfo`] per top-level Application collection, with a `#colNN` suffix on the
//! [`DevicePath`] so they stay addressable as distinct devices.
//!
//! ## ioctl numbers
//! `HIDIOCSFEATURE`/`HIDIOCGFEATURE` are `_IOC(_IOC_WRITE|_IOC_READ, 'H', 0x06/0x07, len)` - a
//! variable-size ioctl whose size field the driver reads from the command number, so it is
//! computed per call. The generic encoding used here is x86_64/aarch64's; other architectures
//! define their own layout, so this file refuses to compile there rather than derive a wrong
//! number. As in `windows_hid.rs`, byte 0 of a feature buffer is the report number (0 if none).

use crate::hid_descriptor;
use crate::{DevicePath, HidDeviceInfo, Transport, WireLock, wire_lock_for};
use anyhow::{Error, Result, anyhow};
use std::ffi::CString;
use std::os::unix::io::RawFd;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

#[cfg(not(any(target_arch = "x86_64", target_arch = "aarch64")))]
compile_error!(
    "the hidraw backend only derives ioctl numbers for the generic asm-generic/ioctl.h encoding \
     (x86_64, aarch64); add and verify other architectures before enabling them"
);

// include/uapi/linux/hidraw.h
const HIDIOC_MAGIC: u32 = b'H' as u32;
const HIDIOCSFEATURE_NR: u32 = 0x06;
const HIDIOCGFEATURE_NR: u32 = 0x07;

// include/uapi/asm-generic/ioctl.h bit layout.
const IOC_WRITE: u32 = 1;
const IOC_READ: u32 = 2;
const IOC_NRSHIFT: u32 = 0;
const IOC_TYPESHIFT: u32 = 8;
const IOC_SIZESHIFT: u32 = 16;
const IOC_DIRSHIFT: u32 = 30;
const IOC_SIZEMASK: u32 = 0x3FFF;

/// `_IOC(_IOC_WRITE|_IOC_READ, 'H', nr, len)`; `len` is masked to the 14-bit size field.
fn feature_ioctl(nr: u32, len: usize) -> libc::c_ulong {
    let size = (len as u32) & IOC_SIZEMASK;
    let dir = IOC_WRITE | IOC_READ;
    ((dir << IOC_DIRSHIFT)
        | (size << IOC_SIZESHIFT)
        | (HIDIOC_MAGIC << IOC_TYPESHIFT)
        | (nr << IOC_NRSHIFT)) as libc::c_ulong
}

fn errno_of(err: &std::io::Error) -> i32 {
    err.raw_os_error().unwrap_or(0)
}

/// ENODEV / ESHUTDOWN mean the device is gone. EPIPE deliberately does NOT: it is the kernel's
/// "endpoint stalled" - the device refusing a request it does not support - and presence is
/// decided by re-enumerating, not by one errno.
fn is_disconnect(errno: i32) -> bool {
    errno == libc::ENODEV || errno == libc::ESHUTDOWN
}

/// The error for one failed device request, naming a stall as a stall rather than a disconnect.
fn device_err(what: &str, err: &std::io::Error) -> Error {
    let errno = errno_of(err);
    if is_disconnect(errno) {
        anyhow!("device disconnected: {err}")
    } else if errno == libc::EPIPE {
        anyhow!("{what}: the device refused the request (endpoint stalled): {err}")
    } else {
        anyhow!("{what} failed: {err}")
    }
}

/// Run a syscall, retrying while it fails with `EINTR` (the feature ioctls block for a whole USB
/// control transfer; a signal in that window must not surface as a failed device write).
fn retry_eintr(mut call: impl FnMut() -> isize) -> std::result::Result<isize, std::io::Error> {
    loop {
        let ret = call();
        if ret >= 0 {
            return Ok(ret);
        }
        let err = std::io::Error::last_os_error();
        if errno_of(&err) != libc::EINTR {
            return Err(err);
        }
    }
}

// ── sysfs enumeration ──────────────────────────────────────────────────────────────────────────

/// Parse `HID_ID=bus:vendor:product` (hex, any width) from a `uevent` file.
fn parse_hid_id(uevent: &str) -> Option<(u16, u16, u16)> {
    for line in uevent.lines() {
        if let Some(rest) = line.strip_prefix("HID_ID=") {
            let mut parts = rest.trim().split(':');
            let bus = u16::from_str_radix(parts.next()?, 16).ok()?;
            let vid = u16::from_str_radix(parts.next()?, 16).ok()?;
            let pid = u16::from_str_radix(parts.next()?, 16).ok()?;
            return Some((bus, vid, pid));
        }
    }
    None
}

const BUS_USB: u16 = 0x0003;
const BUS_BLUETOOTH: u16 = 0x0005;

/// FNV-1a over raw bytes - stable across processes (unlike `DefaultHasher`), so the CLI and any
/// other neuron2 process derive the same lock file for the same device.
fn stable_hash(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in bytes {
        h = (h ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

/// Encode a `DevicePath`: the hidraw node canonical sysfs path plus a 1-based `#colNN` index.
fn encode_path(canonical_sysfs_path: &str, col_index: u32) -> DevicePath {
    DevicePath::from_native(&format!("{canonical_sysfs_path}#col{col_index:02}"))
}

/// Split an encoded path back into (sysfs path, collection index).
fn decode_path(raw: &str) -> Option<(&str, u32)> {
    let idx = raw.rfind("#col")?;
    let digits = raw.get(idx + 4..)?;
    if digits.len() != 2 || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    Some((&raw[..idx], digits.parse().ok()?))
}

/// The `/dev/hidrawN` node a `DevicePath` opens to.
fn hidraw_dev_node(path: &DevicePath) -> Result<String> {
    let raw = path.as_os_str().to_string_lossy();
    let (sysfs_path, _col) =
        decode_path(&raw).ok_or_else(|| anyhow!("not a hidraw DevicePath: {raw:?}"))?;
    let basename = sysfs_path
        .rsplit('/')
        .next()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| anyhow!("malformed hidraw sysfs path: {sysfs_path:?}"))?;
    Ok(format!("/dev/{basename}"))
}

/// Walk up from the hidraw node looking for the nearest ancestor with a readable `product`
/// attribute (only a `usb_device` has one). Bounded so Bluetooth cannot walk forever.
fn usb_product_string(canonical_hidraw_path: &Path) -> Option<String> {
    let mut dir = canonical_hidraw_path.to_path_buf();
    for _ in 0..8 {
        dir = dir.parent()?.to_path_buf();
        if let Ok(s) = std::fs::read_to_string(dir.join("product")) {
            let s = s.trim();
            if !s.is_empty() {
                return Some(s.to_string());
            }
        }
    }
    None
}

/// Enumerate every present `/dev/hidrawN` interface, one [`HidDeviceInfo`] per top-level
/// Application collection. `/sys` reads need no `/dev` permissions. Nodes that race with unplug or
/// cannot be read are skipped.
pub fn enumerate() -> Result<Vec<HidDeviceInfo>> {
    enumerate_in(Path::new("/sys/class/hidraw"))
}

fn enumerate_in(class_root: &Path) -> Result<Vec<HidDeviceInfo>> {
    let mut out = Vec::new();
    let Ok(entries) = std::fs::read_dir(class_root) else {
        return Ok(out); // no hidraw class: an honest empty bus
    };
    for entry in entries.flatten() {
        let device_dir = entry.path().join("device");
        let Ok(uevent) = std::fs::read_to_string(device_dir.join("uevent")) else {
            continue;
        };
        let Some((bus, vid, pid)) = parse_hid_id(&uevent) else {
            continue;
        };
        if bus != BUS_USB && bus != BUS_BLUETOOTH {
            continue;
        }
        let Ok(desc_bytes) = std::fs::read(device_dir.join("report_descriptor")) else {
            continue;
        };
        let Ok(canonical) = std::fs::canonicalize(entry.path()) else {
            continue;
        };
        let canonical_str = canonical.to_string_lossy().into_owned();
        let product = usb_product_string(&canonical).unwrap_or_default();

        for (i, caps) in hid_descriptor::parse(&desc_bytes).into_iter().enumerate() {
            out.push(HidDeviceInfo {
                vid,
                pid,
                usage_page: caps.usage_page,
                usage: caps.usage,
                feature_len: caps.feature_len,
                input_len: caps.input_len,
                output_len: caps.output_len,
                path: encode_path(&canonical_str, (i + 1) as u32),
                product: product.clone(),
            });
        }
    }
    Ok(out)
}

fn open_rdwr(dev_node: &str) -> Result<RawFd> {
    let cpath =
        CString::new(dev_node).map_err(|_| anyhow!("device node path has an embedded NUL"))?;
    // SAFETY: `cpath` is a valid NUL-terminated string for the duration of the call.
    let fd = unsafe { libc::open(cpath.as_ptr(), libc::O_RDWR | libc::O_CLOEXEC) };
    if fd < 0 {
        // The io::Error stays in the chain (same text as before), so callers can tell a
        // permission problem by its `ErrorKind` instead of by its wording.
        let err = std::io::Error::last_os_error();
        return Err(Error::new(err).context(format!("open {dev_node} failed")));
    }
    Ok(fd)
}

/// A control channel to one collection `/dev/hidrawN` interface, opened `O_RDWR | O_CLOEXEC`.
pub struct HidRaw {
    fd: RawFd,
    /// Keyed on the FULL `DevicePath` (sysfs path + colNN), so it serializes handles opened on the
    /// SAME collection. Two collections of one interface can still interleave: a known gap versus
    /// Windows per-collection isolation that hidraw cannot close.
    wire: Arc<WireLock>,
}

impl HidRaw {
    pub fn open(path: &DevicePath) -> Result<Self> {
        let fd = open_rdwr(&hidraw_dev_node(path)?)?;
        Ok(HidRaw {
            fd,
            wire: wire_lock_for(path),
        })
    }
}

impl Drop for HidRaw {
    fn drop(&mut self) {
        // SAFETY: the fd is owned by this value and closed exactly once.
        unsafe {
            libc::close(self.fd);
        }
    }
}

impl Transport for HidRaw {
    fn wire_lock(&self) -> Option<Arc<WireLock>> {
        Some(self.wire.clone())
    }

    fn set_feature(&self, buf: &[u8]) -> Result<()> {
        let req = feature_ioctl(HIDIOCSFEATURE_NR, buf.len());
        // SAFETY: the kernel reads `buf.len()` bytes (encoded in `req`) from the live slice.
        let ret = retry_eintr(|| unsafe { libc::ioctl(self.fd, req as _, buf.as_ptr()) } as isize);
        match ret {
            Ok(_) => Ok(()),
            Err(err) => Err(device_err("HIDIOCSFEATURE", &err)),
        }
    }

    fn get_feature(&self, buf: &mut [u8]) -> Result<usize> {
        let req = feature_ioctl(HIDIOCGFEATURE_NR, buf.len());
        let ptr = buf.as_mut_ptr();
        // SAFETY: the kernel writes at most `buf.len()` bytes (encoded in `req`) into the slice.
        let ret = retry_eintr(|| unsafe { libc::ioctl(self.fd, req as _, ptr) } as isize);
        match ret {
            // The ioctl returns the number of bytes actually transferred: the real short-read count.
            Ok(n) => Ok(n as usize),
            Err(err) => Err(device_err("HIDIOCGFEATURE", &err)),
        }
    }
}

// ── cross-process wire lock (flock) ───────────────────────────────────────────────────────────

/// Bounded wait for the cross-process flock (see the Windows mutex for the reasoning).
const WIRE_FLOCK_WAIT_MS: u32 = 2000;
/// `flock(2)` has no timeout, so the bounded wait is a short-sleep retry loop.
const WIRE_FLOCK_POLL_INTERVAL: Duration = Duration::from_millis(5);

fn lock_dir() -> PathBuf {
    match std::env::var_os("XDG_RUNTIME_DIR").filter(|v| !v.is_empty()) {
        Some(rt) => PathBuf::from(rt).join("neuron2"),
        None => std::env::temp_dir().join("neuron2"),
    }
}

/// The KERNEL half of a [`WireLock`] on Linux: an `flock(2)` on a file named from a stable hash of
/// the `DevicePath`. flock locks belong to the open FILE DESCRIPTION, so independently opened fds
/// (even in one process) contend exactly like separate processes.
pub(crate) struct OsWireFlock {
    fd: RawFd,
}

impl OsWireFlock {
    pub(crate) fn for_path(path: &DevicePath) -> Option<OsWireFlock> {
        let hash = stable_hash(path.as_os_str().to_string_lossy().as_bytes());
        let dir = lock_dir();
        std::fs::create_dir_all(&dir).ok()?;
        Self::open_named(&dir.join(format!("wire-{hash:016x}.lock")))
    }

    /// Create-or-open the lock file and hold its fd. `None` on any failure: the caller degrades to
    /// process-local-only.
    pub(crate) fn open_named(file: &Path) -> Option<OsWireFlock> {
        let cpath = CString::new(file.as_os_str().to_string_lossy().into_owned()).ok()?;
        // SAFETY: valid NUL-terminated path; mode is passed for O_CREAT.
        let fd = unsafe {
            libc::open(
                cpath.as_ptr(),
                libc::O_RDWR | libc::O_CREAT | libc::O_CLOEXEC,
                0o600,
            )
        };
        if fd < 0 {
            None
        } else {
            Some(OsWireFlock { fd })
        }
    }

    pub(crate) fn acquire(&self) -> bool {
        self.acquire_for(WIRE_FLOCK_WAIT_MS)
    }

    pub(crate) fn acquire_for(&self, ms: u32) -> bool {
        let deadline = Instant::now() + Duration::from_millis(u64::from(ms));
        loop {
            // SAFETY: valid owned fd.
            if unsafe { libc::flock(self.fd, libc::LOCK_EX | libc::LOCK_NB) } == 0 {
                return true;
            }
            if Instant::now() >= deadline {
                return false;
            }
            std::thread::sleep(WIRE_FLOCK_POLL_INTERVAL);
        }
    }

    pub(crate) fn release(&self) {
        // SAFETY: valid owned fd.
        unsafe {
            libc::flock(self.fd, libc::LOCK_UN);
        }
    }
}

impl Drop for OsWireFlock {
    fn drop(&mut self) {
        // SAFETY: owned fd closed exactly once.
        unsafe {
            libc::close(self.fd);
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn retry_eintr_retries_only_while_the_errno_is_eintr() {
        let mut calls = 0;
        let out = retry_eintr(|| {
            calls += 1;
            // SAFETY: writing the thread-local errno.
            unsafe { *libc::__errno_location() = libc::EINTR };
            if calls < 3 { -1 } else { 7 }
        });
        assert_eq!(out.ok(), Some(7));
        assert_eq!(calls, 3);

        let mut calls = 0;
        let out = retry_eintr(|| {
            calls += 1;
            // SAFETY: writing the thread-local errno.
            unsafe { *libc::__errno_location() = libc::EIO };
            -1
        });
        assert_eq!(out.err().and_then(|e| e.raw_os_error()), Some(libc::EIO));
        assert_eq!(calls, 1);
    }

    #[test]
    fn a_stall_is_not_a_disconnect() {
        assert!(is_disconnect(libc::ENODEV) && is_disconnect(libc::ESHUTDOWN));
        assert!(!is_disconnect(libc::EPIPE) && !is_disconnect(libc::EIO));
        let stall = device_err(
            "HIDIOCGFEATURE",
            &std::io::Error::from_raw_os_error(libc::EPIPE),
        )
        .to_string();
        assert!(
            stall.contains("refused the request") && !stall.contains("disconnected"),
            "{stall}"
        );
        let gone = device_err(
            "HIDIOCGFEATURE",
            &std::io::Error::from_raw_os_error(libc::ENODEV),
        )
        .to_string();
        assert!(gone.contains("device disconnected"), "{gone}");
    }

    #[test]
    fn parses_hid_id_from_uevent() {
        assert_eq!(
            parse_hid_id("DRIVER=hid-generic\nHID_ID=0003:00001532:0000005A\nHID_NAME=Razer\n"),
            Some((0x0003, 0x1532, 0x005A))
        );
        assert_eq!(parse_hid_id("HID_ID=3:1532:a8\n"), Some((3, 0x1532, 0xA8)));
        assert_eq!(parse_hid_id("DRIVER=x\n"), None);
        assert_eq!(parse_hid_id("HID_ID=not-hex-at-all\n"), None);
        assert_eq!(parse_hid_id("HID_ID=0003:1532\n"), None);
        assert_eq!(parse_hid_id(""), None);
    }

    #[test]
    fn path_encoding_round_trips_and_derives_the_dev_node() {
        let path = encode_path(
            "/sys/devices/pci0000:00/usb1/1-2/1-2:1.0/0003:1532:0091.0001/hidraw/hidraw2",
            7,
        );
        let raw = path.as_os_str().to_string_lossy().into_owned();
        assert!(raw.ends_with("#col07"));
        assert_eq!(decode_path(&raw).map(|(_, c)| c), Some(7));
        assert_eq!(hidraw_dev_node(&path).unwrap(), "/dev/hidraw2");
        assert_eq!(decode_path("/x/hidraw3"), None);
        assert_eq!(decode_path("/x/hidraw3#col1"), None);
        assert_eq!(decode_path("/x/hidraw3#colxx"), None);
    }

    #[test]
    fn feature_ioctl_matches_the_kernel_uapi_header() {
        // HIDIOCGFEATURE(91): dir=3, type='H'=0x48, nr=0x07, size=91.
        let want: u32 = (3u32 << 30) | (91u32 << 16) | (0x48u32 << 8) | 0x07;
        assert_eq!(
            feature_ioctl(HIDIOCGFEATURE_NR, 91),
            libc::c_ulong::from(want)
        );
    }

    #[test]
    fn stable_hash_is_deterministic_and_path_sensitive() {
        assert_eq!(stable_hash(b"/dev/hidraw0"), stable_hash(b"/dev/hidraw0"));
        assert_ne!(stable_hash(b"/dev/hidraw0"), stable_hash(b"/dev/hidraw1"));
    }

    #[test]
    fn flock_excludes_across_separate_opens_of_the_same_file() {
        let dir = std::env::temp_dir().join(format!("n2-wire-selftest-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("wire.lock");
        let a = OsWireFlock::open_named(&file).unwrap();
        let b = OsWireFlock::open_named(&file).unwrap();
        assert!(a.acquire());
        assert!(
            !b.acquire_for(100),
            "second fd must not acquire while the first holds"
        );
        a.release();
        assert!(b.acquire_for(WIRE_FLOCK_WAIT_MS));
        b.release();
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Two top-level collections on one interface: vendor page with a 90-byte feature report, and
    /// a Generic Desktop mouse with a 1-byte input report.
    const TWO_COLLECTION_DESC: &[u8] = &[
        0x06, 0x00, 0xFF, 0x09, 0x01, 0xA1, 0x01, 0x75, 0x08, 0x95, 0x5A, 0xB1, 0x02, 0xC0, 0x05,
        0x01, 0x09, 0x02, 0xA1, 0x01, 0x75, 0x08, 0x95, 0x01, 0x81, 0x02, 0xC0,
    ];

    fn fake_hidraw_node(
        base: &Path,
        port: &str,
        node: &str,
        hid_id: &str,
        product: &str,
    ) -> PathBuf {
        use std::os::unix::fs::symlink;
        let usb_dev = base.join("devices").join(port);
        let iface = usb_dev.join(format!("0003:1532:005A.{port}"));
        let hidraw_dir = iface.join("hidraw").join(node);
        std::fs::create_dir_all(&hidraw_dir).unwrap();
        std::fs::write(usb_dev.join("product"), format!("{product}\n")).unwrap();
        std::fs::write(
            iface.join("uevent"),
            format!("DRIVER=hid-generic\nHID_ID={hid_id}\n"),
        )
        .unwrap();
        std::fs::write(iface.join("report_descriptor"), TWO_COLLECTION_DESC).unwrap();
        symlink("../..", hidraw_dir.join("device")).unwrap();
        let class_root = base.join("class").join("hidraw");
        std::fs::create_dir_all(&class_root).unwrap();
        symlink(&hidraw_dir, class_root.join(node)).unwrap();
        std::fs::canonicalize(&hidraw_dir).unwrap()
    }

    #[test]
    fn enumerates_a_synthetic_sysfs_tree() {
        let base = std::env::temp_dir().join(format!("n2-sysfs-{}-a", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let canonical = fake_hidraw_node(
            &base,
            "1-2",
            "hidraw0",
            "0003:00001532:0000005A",
            "Razer Naga V2 Pro",
        );
        let found = enumerate_in(&base.join("class").join("hidraw")).unwrap();
        assert_eq!(found.len(), 2, "one entry per top-level collection");
        let v = &found[0];
        assert_eq!(
            (v.vid, v.pid, v.usage_page, v.usage),
            (0x1532, 0x005A, 0xFF00, 1)
        );
        assert_eq!(v.feature_len, 91);
        assert_eq!(v.product, "Razer Naga V2 Pro");
        assert_eq!(v.path, encode_path(&canonical.to_string_lossy(), 1));
        assert_eq!(found[1].input_len, 2);
        assert_ne!(v.path, found[1].path);
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn enumeration_skips_other_buses_and_unreadable_nodes() {
        let base = std::env::temp_dir().join(format!("n2-sysfs-{}-b", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let class_root = base.join("class").join("hidraw");
        fake_hidraw_node(&base, "1-3", "hidraw1", "0018:00001532:0000005A", "I2C HID");
        assert!(
            enumerate_in(&class_root).unwrap().is_empty(),
            "non-USB/BT buses are skipped"
        );
        std::fs::create_dir_all(class_root.join("hidraw9")).unwrap();
        assert!(enumerate_in(&class_root).unwrap().is_empty());
        assert!(
            enumerate_in(&base.join("class").join("nope"))
                .unwrap()
                .is_empty()
        );
        let _ = std::fs::remove_dir_all(&base);
    }
}
