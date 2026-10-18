//! Platform-agnostic HID transport: send/receive HID FEATURE reports to a device control pipe.
//!
//! * Windows ([`windows_hid`]) opens with access 0 (feature IOCTLs are `FILE_ANY_ACCESS`, which is
//!   how a protected HID mouse can still be talked to).
//! * Linux ([`hidraw`]) uses `/dev/hidrawN` with the `HIDIOC{S,G}FEATURE` ioctls; [`hid_descriptor`]
//!   recovers per-collection report lengths from the raw report descriptor.
//! * [`mock`] (feature `mock`, always under `cfg(test)`) is the phantom bus tests install.
//!
//! [`WireLock`] serializes request/reply conversations on one control pipe, in-process via a
//! `Mutex` and across processes via a named kernel mutex (Windows) or `flock` (Linux). The kernel
//! half is best effort by design: a bounded 2 s wait and graceful local-only degradation, so a
//! hung foreign process can never deadlock a command.
//!
//! The portable layer never inspects a [`DevicePath`]; each backend alone knows its encoding.
//!
//! ## Hardware policy
//! [`enumerate`] and [`open_path`] consult a three-state policy when `mock`/`cfg(test)` is on:
//! under `cfg(test)` the default is DENIED (an empty bus, opens fail), so a test can never reach
//! real hardware by forgetting a gate. Release builds compile the policy away entirely.

use anyhow::Result;
use std::collections::HashMap;
use std::ffi::{OsStr, OsString};
#[cfg(any(test, feature = "mock"))]
use std::sync::RwLock;
use std::sync::{Arc, LazyLock, Mutex, PoisonError};

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub mod hid_descriptor;
#[cfg(target_os = "linux")]
mod hidraw;
#[cfg(any(test, feature = "mock"))]
pub mod mock;
#[cfg(windows)]
mod windows_hid;

/// An opaque handle key identifying one enumerated HID interface.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct DevicePath(OsString);

impl DevicePath {
    /// The backend converts this to its native path type.
    #[must_use]
    pub fn as_os_str(&self) -> &OsStr {
        &self.0
    }

    /// Build from a native path string. Production constructor for the Linux backend; also the
    /// seam tests and mocks use to fabricate synthetic paths on any platform.
    #[must_use]
    pub fn from_native(s: &str) -> DevicePath {
        DevicePath(OsString::from(s))
    }

    /// Build from a Windows wide string, stripping one trailing NUL if present.
    #[cfg(windows)]
    #[must_use]
    pub fn from_wide(w: &[u16]) -> DevicePath {
        use std::os::windows::ffi::OsStringExt;
        let trimmed = match w.last() {
            Some(0) => &w[..w.len() - 1],
            _ => w,
        };
        DevicePath(OsString::from_wide(trimmed))
    }

    /// The NUL-terminated wide string `CreateFileW` consumes.
    #[cfg(windows)]
    #[must_use]
    pub fn to_wide_nul(&self) -> Vec<u16> {
        use std::os::windows::ffi::OsStrExt;
        self.0.encode_wide().chain(std::iter::once(0)).collect()
    }
}

/// One enumerated HID collection.
#[derive(Clone)]
pub struct HidDeviceInfo {
    pub vid: u16,
    pub pid: u16,
    pub usage_page: u16,
    pub usage: u16,
    /// Feature report byte length (`HIDP_CAPS.FeatureReportByteLength`): 91 for the razer pipe.
    pub feature_len: u16,
    pub input_len: u16,
    pub output_len: u16,
    /// Platform-opaque handle key.
    pub path: DevicePath,
    /// The USB product string, empty when the OS offers none.
    pub product: String,
}

impl HidDeviceInfo {
    /// The identity of the PHYSICAL unit this collection belongs to - see [`path_instance`].
    #[must_use]
    pub fn instance(&self) -> String {
        path_instance(&self.path.0.to_string_lossy())
    }
}

/// Truncate a Linux sysfs path at the USB DEVICE node: the bare bus-port component (`1-2`, or
/// `1-2.4` behind a hub) that appears before its own interface child (`1-2:1.0`). This drops the
/// interface, the HID bus device (which embeds a per-interface counter), the hidraw node name and
/// the `#colNN` suffix, collapsing every collection of one physical mouse to one instance. A
/// Windows-shaped path has no such component, so this is a no-op for it.
fn truncate_at_usb_device_node(path: &str) -> &str {
    fn is_usb_device_component(s: &str) -> bool {
        !s.is_empty()
            && s.contains('-')
            && !s.contains(':')
            && s.chars()
                .all(|c| c.is_ascii_digit() || c == '-' || c == '.')
    }
    let parts: Vec<&str> = path.split('/').collect();
    match parts.iter().rposition(|s| is_usb_device_component(s)) {
        Some(idx) => {
            let end = parts[..=idx].iter().map(|s| s.len() + 1).sum::<usize>() - 1;
            &path[..end]
        }
        None => path,
    }
}

/// Reduce a raw HID path to the identity of the PHYSICAL device: the thing that tells "two
/// collections of one device" apart from "two identical devices".
///
/// Windows shape: `\\?\hid#vid_1532&pid_0221&mi_01&col02#8&2f5ca30f&0&0001#{guid}`. `mi_XX` and
/// `colXX` are interface-level and stripped, as is the trailing class `#{guid}`; vid/pid plus the
/// container id is what survives. Regex-free by design.
#[must_use]
pub fn path_instance(path: &str) -> String {
    let lower = truncate_at_usb_device_node(path).to_ascii_lowercase();
    let without_guid = match lower.rfind("#{") {
        Some(i) => &lower[..i],
        None => lower.as_str(),
    };
    without_guid
        .split('#')
        .map(|segment| {
            segment
                .split('&')
                .filter(|part| !(part.starts_with("mi_") || part.starts_with("col")))
                .collect::<Vec<_>>()
                .join("&")
        })
        .collect::<Vec<_>>()
        .join("#")
}

/// Process-global `DevicePath` -> wire-lock registry. Strong Arcs, never evicted: the set of
/// control pipes on one machine is tiny, and a stable Arc means two opens always share the lock.
static WIRE_LOCKS: LazyLock<Mutex<HashMap<DevicePath, Arc<WireLock>>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

/// Resolve (creating on first sight) the shared wire lock for `path`. Every backend `open` calls
/// this so two handles onto the same pipe hold the IDENTICAL `Arc<WireLock>`.
#[cfg_attr(not(any(windows, target_os = "linux")), allow(dead_code))]
pub(crate) fn wire_lock_for(path: &DevicePath) -> Arc<WireLock> {
    let mut locks = WIRE_LOCKS.lock().unwrap_or_else(PoisonError::into_inner);
    locks
        .entry(path.clone())
        .or_insert_with(|| Arc::new(WireLock::for_path(path)))
        .clone()
}

/// The per-pipe wire lock: a process-local `Mutex` (poison-recovered) layered over an OS lock so
/// pair-atomicity holds across processes. Acquisition order: local first (at most one thread per
/// process ever waits on the OS object), then the OS lock with a bounded 2 s wait. Timeout or
/// failure degrades to local-only; `WAIT_ABANDONED` counts as acquired (the previous holder died).
pub struct WireLock {
    local: Mutex<()>,
    #[cfg(windows)]
    os: Option<windows_hid::OsWireMutex>,
    #[cfg(target_os = "linux")]
    os: Option<hidraw::OsWireFlock>,
}

impl WireLock {
    /// A process-local-only lock - for fakes and platforms with no kernel half.
    #[must_use]
    pub fn new_local() -> WireLock {
        WireLock {
            local: Mutex::new(()),
            #[cfg(any(windows, target_os = "linux"))]
            os: None,
        }
    }

    #[cfg_attr(not(any(windows, target_os = "linux")), allow(dead_code))]
    fn for_path(path: &DevicePath) -> WireLock {
        #[cfg(windows)]
        {
            WireLock {
                local: Mutex::new(()),
                os: windows_hid::OsWireMutex::for_path(path),
            }
        }
        #[cfg(target_os = "linux")]
        {
            WireLock {
                local: Mutex::new(()),
                os: hidraw::OsWireFlock::for_path(path),
            }
        }
        #[cfg(not(any(windows, target_os = "linux")))]
        {
            let _ = path;
            WireLock::new_local()
        }
    }

    /// Hold the wire for ONE request/reply conversation. Releases both halves on drop.
    pub fn acquire(&self) -> WireGuard<'_> {
        let local = self.local.lock().unwrap_or_else(PoisonError::into_inner);
        #[cfg(any(windows, target_os = "linux"))]
        #[allow(clippy::redundant_closure_for_method_calls)]
        let held = self.os.as_ref().is_some_and(|m| m.acquire());
        WireGuard {
            _local: local,
            #[cfg(any(windows, target_os = "linux"))]
            os: if held { self.os.as_ref() } else { None },
        }
    }
}

/// RAII guard from [`WireLock::acquire`]. `!Send` by construction (holds a `MutexGuard`), which
/// also guarantees the OS lock is released by the thread that acquired it (a Win32 requirement).
pub struct WireGuard<'a> {
    _local: std::sync::MutexGuard<'a, ()>,
    #[cfg(windows)]
    os: Option<&'a windows_hid::OsWireMutex>,
    #[cfg(target_os = "linux")]
    os: Option<&'a hidraw::OsWireFlock>,
}

#[cfg(any(windows, target_os = "linux"))]
impl Drop for WireGuard<'_> {
    fn drop(&mut self) {
        if let Some(m) = self.os {
            m.release();
        }
    }
}

// Compile-time pin of the soundness claim above: `WireGuard` must stay `!Send`. If it ever became
// `Send`, both `AmbiguousIfSend` impls would apply and this fails to compile.
const _: () = {
    trait AmbiguousIfSend<A> {
        fn some() {}
    }
    impl<T: ?Sized> AmbiguousIfSend<()> for T {}
    impl<T: ?Sized + Send> AmbiguousIfSend<u8> for T {}
    let _ = <WireGuard<'static> as AmbiguousIfSend<_>>::some;
};

/// A feature-report channel to one device: the SetFeature request / GetFeature reply pair that
/// `razer_report` speaks.
pub trait Transport {
    /// Send a feature report (byte 0 is the report id, 0 when unnumbered).
    fn set_feature(&self, buf: &[u8]) -> Result<()>;

    /// Pull a feature report into `buf`; returns HOW MANY BYTES were actually filled. The count
    /// makes a short read visible: callers must reject a structurally short frame rather than
    /// trust zero-padding.
    fn get_feature(&self, buf: &mut [u8]) -> Result<usize>;

    /// The per-pipe WIRE LOCK shared by every transport opened on the same `DevicePath`, or
    /// `None` for a transport with no shared identity (test fakes). The conversation OWNER holds
    /// it for ONE request/reply conversation, not per call, so the pair stays atomic.
    fn wire_lock(&self) -> Option<Arc<WireLock>> {
        None
    }
}

/// A source of HID devices. Implement this to stand in for real hardware.
pub trait Backend: Send + Sync {
    fn enumerate(&self) -> Result<Vec<HidDeviceInfo>>;
    fn open_path(&self, path: &DevicePath) -> Result<Box<dyn Transport>>;
}

// ── the hardware policy ────────────────────────────────────────────────────────────────────────

/// Where this process's devices come from (only exists in test/mock builds).
#[derive(Clone)]
#[cfg(any(test, feature = "mock"))]
enum Policy {
    /// The platform HID backend - the real wire.
    Real,
    /// No hardware is reachable. The default under `cfg(test)`.
    Denied,
    /// A phantom stands in for the bus.
    Fake(Arc<dyn Backend>),
}

/// `None` = "not yet decided", resolved to the build default on first read.
#[cfg(any(test, feature = "mock"))]
static POLICY: RwLock<Option<Policy>> = RwLock::new(None);

#[cfg(any(test, feature = "mock"))]
fn policy() -> Policy {
    let current = POLICY
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .clone();
    // Denied under this crate's own tests; Real otherwise (downstream test crates must opt in to
    // denial with `deny_hardware()`, since they link this crate without `cfg(test)`).
    current.unwrap_or(if cfg!(test) {
        Policy::Denied
    } else {
        Policy::Real
    })
}

#[cfg(any(test, feature = "mock"))]
fn set_policy(p: Policy) -> BackendGuard {
    let mut slot = POLICY.write().unwrap_or_else(PoisonError::into_inner);
    let previous = slot.clone();
    *slot = Some(p);
    BackendGuard(previous)
}

/// Restores whatever policy was in force before this guard was created when dropped, so nested
/// scopes unwind correctly.
#[cfg(any(test, feature = "mock"))]
#[must_use = "the policy reverts as soon as this guard is dropped"]
pub struct BackendGuard(Option<Policy>);

#[cfg(any(test, feature = "mock"))]
impl Drop for BackendGuard {
    fn drop(&mut self) {
        *POLICY.write().unwrap_or_else(PoisonError::into_inner) = self.0.take();
    }
}

/// Serve every device from `backend` until the guard drops. PROCESS-GLOBAL: tests that install a
/// backend must serialize against each other ([`mock::test_lock`]).
#[cfg(any(test, feature = "mock"))]
pub fn install_backend(backend: Arc<dyn Backend>) -> BackendGuard {
    set_policy(Policy::Fake(backend))
}

/// Opt IN to the real wire, for `#[ignore]`d probes that genuinely need hardware.
#[cfg(any(test, feature = "mock"))]
pub fn allow_real_hardware() -> BackendGuard {
    set_policy(Policy::Real)
}

/// Cut this process off from hardware until the guard drops.
#[cfg(any(test, feature = "mock"))]
pub fn deny_hardware() -> BackendGuard {
    set_policy(Policy::Denied)
}

#[cfg(any(test, feature = "mock"))]
const DENIED: &str = "real hardware is denied in this build - install a phantom with \
                      install_backend(), or opt in with allow_real_hardware()";

/// Enumerate every present HID interface.
pub fn enumerate() -> Result<Vec<HidDeviceInfo>> {
    #[cfg(any(test, feature = "mock"))]
    match policy() {
        Policy::Fake(b) => return b.enumerate(),
        // An honest empty bus, not an error: the production code already handles "nothing found".
        Policy::Denied => return Ok(Vec::new()),
        Policy::Real => {}
    }
    platform_enumerate()
}

/// Open one enumerated interface for feature-report conversations.
pub fn open_path(path: &DevicePath) -> Result<Box<dyn Transport>> {
    #[cfg(any(test, feature = "mock"))]
    match policy() {
        Policy::Fake(b) => return b.open_path(path),
        Policy::Denied => anyhow::bail!("{DENIED}"),
        Policy::Real => {}
    }
    platform_open_path(path)
}

#[cfg(windows)]
fn platform_enumerate() -> Result<Vec<HidDeviceInfo>> {
    windows_hid::enumerate()
}

#[cfg(windows)]
fn platform_open_path(path: &DevicePath) -> Result<Box<dyn Transport>> {
    Ok(Box::new(windows_hid::WinHid::open(path)?))
}

#[cfg(target_os = "linux")]
fn platform_enumerate() -> Result<Vec<HidDeviceInfo>> {
    hidraw::enumerate()
}

#[cfg(target_os = "linux")]
fn platform_open_path(path: &DevicePath) -> Result<Box<dyn Transport>> {
    Ok(Box::new(hidraw::HidRaw::open(path)?))
}

#[cfg(not(any(windows, target_os = "linux")))]
fn platform_enumerate() -> Result<Vec<HidDeviceInfo>> {
    anyhow::bail!("transport not implemented on this platform (Windows and Linux only)")
}

#[cfg(not(any(windows, target_os = "linux")))]
fn platform_open_path(_path: &DevicePath) -> Result<Box<dyn Transport>> {
    anyhow::bail!("transport not implemented on this platform (Windows and Linux only)")
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn windows_shaped_paths_collapse_collections_but_not_units() {
        let a = r"\\?\hid#vid_1532&pid_0221&mi_01&col02#8&2f5ca30f&0&0001#{4d1e55b2-f16f-11cf-88cb-001111000030}";
        let a2 = r"\\?\hid#vid_1532&pid_0221&mi_00&col01#8&2f5ca30f&0&0001#{4d1e55b2-f16f-11cf-88cb-001111000030}";
        let b = r"\\?\hid#vid_1532&pid_0221&mi_01&col02#8&9999aaaa&0&0002#{4d1e55b2-f16f-11cf-88cb-001111000030}";
        assert_eq!(path_instance(a), path_instance(a2));
        assert_ne!(path_instance(a), path_instance(b));
        assert_eq!(
            path_instance(a),
            r"\\?\hid#vid_1532&pid_0221#8&2f5ca30f&0&0001"
        );
    }

    #[test]
    fn linux_paths_collapse_by_usb_port() {
        let i0 = "/sys/devices/pci0000:00/0000:00:14.0/usb1/1-2/1-2:1.0/0003:1532:0091.0001/hidraw/hidraw0#col01";
        let i1 = "/sys/devices/pci0000:00/0000:00:14.0/usb1/1-2/1-2:1.1/0003:1532:0092.0002/hidraw/hidraw1#col01";
        let c2 = "/sys/devices/pci0000:00/0000:00:14.0/usb1/1-2/1-2:1.0/0003:1532:0091.0001/hidraw/hidraw0#col02";
        let p3 = "/sys/devices/pci0000:00/0000:00:14.0/usb1/1-3/1-3:1.0/0003:1532:0093.0001/hidraw/hidraw2#col01";
        let hub = "/sys/devices/pci0000:00/usb1/1-2/1-2.4/1-2.4:1.0/0003:1532:0091.0001/hidraw/hidraw0#col01";
        assert_eq!(
            path_instance(i0),
            path_instance(i1),
            "two interfaces, one unit"
        );
        assert_eq!(
            path_instance(i0),
            path_instance(c2),
            "two collections, one unit"
        );
        assert_ne!(
            path_instance(i0),
            path_instance(p3),
            "different ports stay distinct"
        );
        assert!(
            path_instance(hub).ends_with("1-2.4"),
            "{}",
            path_instance(hub)
        );
    }

    #[test]
    fn device_path_round_trips_and_info_instance_uses_it() {
        let p = DevicePath::from_native("/sys/x/usb1/1-2/1-2:1.0/h/hidraw/hidraw0#col01");
        assert_eq!(
            p.as_os_str(),
            OsStr::new("/sys/x/usb1/1-2/1-2:1.0/h/hidraw/hidraw0#col01")
        );
        let info = HidDeviceInfo {
            vid: 0x1532,
            pid: 1,
            usage_page: 1,
            usage: 2,
            feature_len: 91,
            input_len: 0,
            output_len: 0,
            path: p,
            product: String::new(),
        };
        assert_eq!(info.instance(), "/sys/x/usb1/1-2");
    }

    #[test]
    fn wire_lock_is_shared_per_path_and_excludes_threads() {
        let p = DevicePath::from_native("synthetic-wire-lock-path");
        let a = wire_lock_for(&p);
        let b = wire_lock_for(&p);
        assert!(Arc::ptr_eq(&a, &b), "same path, same lock");
        let other = wire_lock_for(&DevicePath::from_native("synthetic-other"));
        assert!(!Arc::ptr_eq(&a, &other));

        let local = Arc::new(WireLock::new_local());
        let counter = Arc::new(Mutex::new(0u32));
        let inside = Arc::new(std::sync::atomic::AtomicU32::new(0));
        let handles: Vec<_> = (0..4)
            .map(|_| {
                let (l, c, i) = (local.clone(), counter.clone(), inside.clone());
                std::thread::spawn(move || {
                    for _ in 0..50 {
                        let _g = l.acquire();
                        let n = i.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                        assert_eq!(n, 0, "two threads inside one conversation");
                        *c.lock().unwrap() += 1;
                        i.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
                    }
                })
            })
            .collect();
        for h in handles {
            h.join().unwrap();
        }
        assert_eq!(*counter.lock().unwrap(), 200);
    }

    #[test]
    fn default_policy_under_test_is_denied_and_honest() {
        let _lock = mock::test_lock();
        assert!(enumerate().unwrap().is_empty(), "denied bus is empty");
        let err = open_path(&DevicePath::from_native("x"))
            .err()
            .expect("open must fail");
        assert!(err.to_string().contains("denied"), "{err}");
    }

    struct Null;
    impl Transport for Null {
        fn set_feature(&self, _: &[u8]) -> Result<()> {
            Ok(())
        }
        fn get_feature(&self, b: &mut [u8]) -> Result<usize> {
            Ok(b.len())
        }
    }
    struct OneDevice;
    impl Backend for OneDevice {
        fn enumerate(&self) -> Result<Vec<HidDeviceInfo>> {
            Ok(vec![HidDeviceInfo {
                vid: 0x1532,
                pid: 7,
                usage_page: 1,
                usage: 2,
                feature_len: 91,
                input_len: 0,
                output_len: 0,
                path: DevicePath::from_native("one"),
                product: "p".into(),
            }])
        }
        fn open_path(&self, _: &DevicePath) -> Result<Box<dyn Transport>> {
            Ok(Box::new(Null))
        }
    }

    #[test]
    fn guards_nest_and_restore_the_previous_policy() {
        let _lock = mock::test_lock();
        {
            let _outer = install_backend(Arc::new(OneDevice));
            assert_eq!(enumerate().unwrap().len(), 1);
            {
                let _inner = deny_hardware();
                assert!(enumerate().unwrap().is_empty());
            }
            assert_eq!(
                enumerate().unwrap().len(),
                1,
                "inner guard restores the outer backend"
            );
            let t = open_path(&DevicePath::from_native("one")).unwrap();
            let mut b = [0u8; 3];
            assert_eq!(t.get_feature(&mut b).unwrap(), 3);
            assert!(t.wire_lock().is_none(), "default trait body");
        }
        assert!(
            enumerate().unwrap().is_empty(),
            "back to the denied default"
        );
    }
}
