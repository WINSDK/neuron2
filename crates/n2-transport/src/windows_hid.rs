//! Windows HID transport via the Win32 API (windows-sys). The control collection is opened with
//! `dwDesiredAccess = 0`: Windows blocks `GENERIC_READ/WRITE` on a mouse, but `HidD_Get/SetFeature`
//! are `FILE_ANY_ACCESS` IOCTLs, so access 0 works.

use crate::{DevicePath, HidDeviceInfo, Transport, WireLock, wire_lock_for};
use anyhow::{Result, bail};
use std::ffi::c_void;
use std::ptr;
use std::sync::Arc;
use windows_sys::Win32::Devices::DeviceAndDriverInstallation::{
    DIGCF_DEVICEINTERFACE, DIGCF_PRESENT, SP_DEVICE_INTERFACE_DATA,
    SP_DEVICE_INTERFACE_DETAIL_DATA_W, SetupDiDestroyDeviceInfoList, SetupDiEnumDeviceInterfaces,
    SetupDiGetClassDevsW, SetupDiGetDeviceInterfaceDetailW,
};
use windows_sys::Win32::Devices::HumanInterfaceDevice::{
    HIDD_ATTRIBUTES, HIDP_CAPS, HidD_FreePreparsedData, HidD_GetAttributes, HidD_GetFeature,
    HidD_GetHidGuid, HidD_GetPreparsedData, HidD_GetProductString, HidD_SetFeature, HidP_GetCaps,
};
use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE};
use windows_sys::Win32::Security::{
    ACL, InitializeSecurityDescriptor, SECURITY_ATTRIBUTES, SECURITY_DESCRIPTOR,
    SetSecurityDescriptorDacl,
};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
};
use windows_sys::Win32::System::Threading::{CreateMutexW, ReleaseMutex, WaitForSingleObject};
use windows_sys::core::GUID;

const HIDP_OK: i32 = 0x0011_0000; // HIDP_STATUS_SUCCESS
const WAIT_OBJECT_0: u32 = 0;
const WAIT_ABANDONED_0: u32 = 0x80; // mutex holder DIED - ownership transferred to us
const SECURITY_DESCRIPTOR_REVISION: u32 = 1;
/// Bounded wait for the cross-process wire mutex: a conversation legitimately holds <= ~600 ms, so
/// 2 s means the foreign holder is wedged - proceed with only the process-local lock.
const WIRE_OS_WAIT_MS: u32 = 2000;

/// Read a NUL-terminated wide string (including the terminator) from `p`.
///
/// # Safety
/// `p` must point at a valid NUL-terminated UTF-16 string.
unsafe fn wide_from_ptr(p: *const u16) -> Vec<u16> {
    let mut v = Vec::new();
    let mut i = 0isize;
    loop {
        // SAFETY: the caller guarantees termination, so every read up to and including the NUL is
        // inside the string.
        let c = unsafe { *p.offset(i) };
        v.push(c);
        if c == 0 {
            break;
        }
        i += 1;
    }
    v
}

/// Query one device-interface path for its identity and report sizes (access 0 works on protected
/// collections). `None` when the path cannot be opened or described.
fn query(path: &[u16]) -> Option<HidDeviceInfo> {
    // SAFETY: `path` is a NUL-terminated wide buffer; every out-pointer below is a live local that
    // the callee fills; handles and preparsed data are released on every path.
    unsafe {
        let h = CreateFileW(
            path.as_ptr(),
            0,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            ptr::null(),
            OPEN_EXISTING,
            0,
            ptr::null_mut(),
        );
        if h == INVALID_HANDLE_VALUE {
            return None;
        }
        let mut info = None;
        let mut attr: HIDD_ATTRIBUTES = std::mem::zeroed();
        attr.Size = std::mem::size_of::<HIDD_ATTRIBUTES>() as u32;
        if HidD_GetAttributes(h, &raw mut attr) {
            let mut pp: isize = 0; // PHIDP_PREPARSED_DATA is an opaque isize in windows-sys
            if HidD_GetPreparsedData(h, &raw mut pp) {
                let mut caps: HIDP_CAPS = std::mem::zeroed();
                if HidP_GetCaps(pp, &raw mut caps) == HIDP_OK {
                    // IOCTL_HID_GET_PRODUCT_STRING is FILE_ANY_ACCESS too. Best effort.
                    let mut prod = [0u16; 127];
                    let product = if HidD_GetProductString(
                        h,
                        prod.as_mut_ptr().cast::<c_void>(),
                        (prod.len() * 2) as u32,
                    ) {
                        let end = prod.iter().position(|&c| c == 0).unwrap_or(prod.len());
                        String::from_utf16_lossy(&prod[..end]).trim().to_string()
                    } else {
                        String::new()
                    };
                    info = Some(HidDeviceInfo {
                        vid: attr.VendorID,
                        pid: attr.ProductID,
                        usage_page: caps.UsagePage,
                        usage: caps.Usage,
                        feature_len: caps.FeatureReportByteLength,
                        input_len: caps.InputReportByteLength,
                        output_len: caps.OutputReportByteLength,
                        path: DevicePath::from_wide(path),
                        product,
                    });
                }
                HidD_FreePreparsedData(pp);
            }
        }
        CloseHandle(h);
        info
    }
}

/// Enumerate every present HID interface.
pub fn enumerate() -> Result<Vec<HidDeviceInfo>> {
    let mut out = Vec::new();
    // SAFETY: standard SetupAPI enumeration; the device-info set is destroyed before returning and
    // the detail buffer outlives every pointer taken into it.
    unsafe {
        let mut guid: GUID = std::mem::zeroed();
        HidD_GetHidGuid(&raw mut guid);
        let set = SetupDiGetClassDevsW(
            &raw const guid,
            ptr::null(),
            ptr::null_mut(),
            DIGCF_PRESENT | DIGCF_DEVICEINTERFACE,
        );
        if set == -1 {
            bail!("SetupDiGetClassDevs failed");
        }
        let mut idx = 0u32;
        loop {
            let mut ifa: SP_DEVICE_INTERFACE_DATA = std::mem::zeroed();
            ifa.cbSize = std::mem::size_of::<SP_DEVICE_INTERFACE_DATA>() as u32;
            if SetupDiEnumDeviceInterfaces(set, ptr::null_mut(), &raw const guid, idx, &raw mut ifa)
                == 0
            {
                break;
            }
            idx += 1;

            let mut req = 0u32;
            SetupDiGetDeviceInterfaceDetailW(
                set,
                &raw const ifa,
                ptr::null_mut(),
                0,
                &raw mut req,
                ptr::null_mut(),
            );
            if req == 0 {
                continue;
            }
            // u64-backed so the detail struct is suitably aligned.
            let mut buf = vec![0u64; (req as usize).div_ceil(8)];
            let detail = buf.as_mut_ptr().cast::<SP_DEVICE_INTERFACE_DETAIL_DATA_W>();
            // cbSize is the size of the fixed header: 8 on 64-bit, 6 on 32-bit.
            (*detail).cbSize = if cfg!(target_pointer_width = "64") {
                8
            } else {
                6
            };
            if SetupDiGetDeviceInterfaceDetailW(
                set,
                &raw const ifa,
                detail,
                req,
                &raw mut req,
                ptr::null_mut(),
            ) == 0
            {
                continue;
            }
            let path_ptr = ptr::addr_of!((*detail).DevicePath).cast::<u16>();
            let path = wide_from_ptr(path_ptr);
            if let Some(info) = query(&path) {
                out.push(info);
            }
        }
        SetupDiDestroyDeviceInfoList(set);
    }
    Ok(out)
}

/// A feature-report handle onto one control collection.
pub struct WinHid {
    handle: HANDLE,
    wire: Arc<WireLock>,
}

// SAFETY: a HANDLE is a kernel-object reference; HidD_Get/SetFeature are thread-safe calls on it
// and conversations are serialized by the wire lock.
unsafe impl Send for WinHid {}

impl WinHid {
    pub fn open(path: &DevicePath) -> Result<Self> {
        let wide = path.to_wide_nul();
        // SAFETY: `wide` is NUL-terminated and outlives the call.
        let h = unsafe {
            CreateFileW(
                wide.as_ptr(),
                0,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                ptr::null(),
                OPEN_EXISTING,
                0,
                ptr::null_mut(),
            )
        };
        if h == INVALID_HANDLE_VALUE {
            bail!("CreateFile on control interface failed");
        }
        Ok(WinHid {
            handle: h,
            wire: wire_lock_for(path),
        })
    }
}

impl Drop for WinHid {
    fn drop(&mut self) {
        // SAFETY: the handle is owned by this value and closed exactly once.
        unsafe {
            CloseHandle(self.handle);
        }
    }
}

impl Transport for WinHid {
    fn wire_lock(&self) -> Option<Arc<WireLock>> {
        Some(self.wire.clone())
    }

    fn set_feature(&self, buf: &[u8]) -> Result<()> {
        // SAFETY: `buf` is a live slice for the duration of the call.
        let ok = unsafe {
            HidD_SetFeature(self.handle, buf.as_ptr().cast::<c_void>(), buf.len() as u32)
        };
        if !ok {
            bail!("HidD_SetFeature failed");
        }
        Ok(())
    }

    fn get_feature(&self, buf: &mut [u8]) -> Result<usize> {
        // SAFETY: `buf` is a live mutable slice for the duration of the call.
        let ok = unsafe {
            HidD_GetFeature(
                self.handle,
                buf.as_mut_ptr().cast::<c_void>(),
                buf.len() as u32,
            )
        };
        if !ok {
            bail!("HidD_GetFeature failed");
        }
        // All-or-nothing at this layer: the driver transfers the whole declared report or fails.
        Ok(buf.len())
    }
}

/// The KERNEL half of a [`WireLock`]: a named Win32 mutex shared by every process on this login
/// session that opens the same control pipe.
pub(crate) struct OsWireMutex {
    handle: HANDLE,
}

// SAFETY: the HANDLE is a kernel-object reference; WaitForSingleObject/ReleaseMutex are
// thread-safe entry points. The rule that a mutex is released by the thread that acquired it is
// enforced structurally: `WireGuard` holds a `MutexGuard` and is `!Send`.
unsafe impl Send for OsWireMutex {}
unsafe impl Sync for OsWireMutex {}

impl OsWireMutex {
    /// The named mutex for a device pipe. The name must be STABLE ACROSS PROCESSES, so it is an
    /// FNV-1a hash of the path (not `DefaultHasher`, whose keys are randomized per process).
    pub(crate) fn for_path(path: &DevicePath) -> Option<OsWireMutex> {
        let mut h: u64 = 0xcbf2_9ce4_8422_2325;
        for unit in path.to_wide_nul() {
            for b in unit.to_le_bytes() {
                h = (h ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01b3);
            }
        }
        Self::open_named(&format!("Local\\neuron2-wire-{h:016x}"))
    }

    /// Create or open the named mutex with an explicit NULL DACL so local processes with
    /// different tokens can share the lock. Acquisition is bounded (see `WIRE_OS_WAIT_MS`).
    pub(crate) fn open_named(name: &str) -> Option<OsWireMutex> {
        // SAFETY: all pointers are to live locals; the security descriptor is only read during
        // the CreateMutexW call.
        unsafe {
            let mut sd: SECURITY_DESCRIPTOR = std::mem::zeroed();
            let psd = (&raw mut sd).cast::<c_void>();
            if InitializeSecurityDescriptor(psd, SECURITY_DESCRIPTOR_REVISION) == 0 {
                return None;
            }
            // present=TRUE + dacl=NULL is the documented "NULL DACL" (allow everyone) shape.
            if SetSecurityDescriptorDacl(psd, 1, ptr::null::<ACL>(), 0) == 0 {
                return None;
            }
            let sa = SECURITY_ATTRIBUTES {
                nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
                lpSecurityDescriptor: psd,
                bInheritHandle: 0,
            };
            let wide: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
            // bInitialOwner = FALSE: creating must not implicitly acquire.
            let handle = CreateMutexW(&raw const sa, 0, wide.as_ptr());
            if handle.is_null() {
                None
            } else {
                Some(OsWireMutex { handle })
            }
        }
    }

    /// Bounded acquire; `true` = held. `WAIT_ABANDONED` counts as held.
    pub(crate) fn acquire(&self) -> bool {
        self.acquire_for(WIRE_OS_WAIT_MS)
    }

    pub(crate) fn acquire_for(&self, ms: u32) -> bool {
        // SAFETY: valid owned handle.
        matches!(
            unsafe { WaitForSingleObject(self.handle, ms) },
            WAIT_OBJECT_0 | WAIT_ABANDONED_0
        )
    }

    pub(crate) fn release(&self) {
        // SAFETY: valid owned handle; called only by the acquiring thread.
        unsafe {
            ReleaseMutex(self.handle);
        }
    }
}

impl Drop for OsWireMutex {
    fn drop(&mut self) {
        // SAFETY: owned handle closed exactly once.
        unsafe {
            CloseHandle(self.handle);
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use std::sync::mpsc;
    use std::time::Duration;

    /// Two separately opened handles to one NAMED kernel mutex - the same object topology two
    /// processes have. A second handle must block while the first holds, then proceed on release.
    #[test]
    fn named_kernel_mutex_excludes_across_separate_handles() {
        let name = format!("Local\\n2-wire-selftest-{}", std::process::id());
        let a = OsWireMutex::open_named(&name).unwrap();
        let b = OsWireMutex::open_named(&name).unwrap();
        assert!(a.acquire(), "first handle acquires immediately");

        let (ready_tx, ready_rx) = mpsc::channel();
        let (got_tx, got_rx) = mpsc::channel();
        // A named mutex is recursive PER THREAD, so exclusion must be proven from another thread.
        let waiter = std::thread::spawn(move || {
            ready_tx.send(()).unwrap();
            assert!(
                b.acquire(),
                "second handle acquires once the first releases"
            );
            let _ = got_tx.send(());
            b.release();
        });
        ready_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(
            got_rx.recv_timeout(Duration::from_millis(250)).is_err(),
            "the second handle acquired while the first still held it"
        );
        a.release();
        got_rx
            .recv_timeout(Duration::from_secs(5))
            .expect("release must hand the mutex over");
        waiter.join().unwrap();
    }

    #[test]
    fn acquire_for_times_out_while_another_thread_holds() {
        let name = format!("Local\\n2-wire-timeout-{}", std::process::id());
        let a = OsWireMutex::open_named(&name).unwrap();
        let b = OsWireMutex::open_named(&name).unwrap();
        let (held_tx, held_rx) = mpsc::channel();
        let (done_tx, done_rx) = mpsc::channel::<()>();
        let holder = std::thread::spawn(move || {
            assert!(a.acquire());
            held_tx.send(()).unwrap();
            let _ = done_rx.recv_timeout(Duration::from_secs(5));
            a.release();
        });
        held_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(!b.acquire_for(100), "must time out while held elsewhere");
        done_tx.send(()).unwrap();
        holder.join().unwrap();
        assert!(b.acquire_for(2000));
        b.release();
    }

    /// Touches the real HID stack (read-only), so it is a manual probe: `cargo test -- --ignored`.
    #[test]
    #[ignore = "enumerates real hardware"]
    fn real_enumeration_does_not_crash() {
        // Read-only; opens collections at access 0 to read caps. Works with or without devices.
        let found = enumerate().unwrap();
        for d in &found {
            assert!(d.path.to_wide_nul().last() == Some(&0));
        }
    }
}
