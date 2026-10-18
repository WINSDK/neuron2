//! The phantom bus: a [`Backend`] built from [`Phantom`] devices. This module is only the
//! plumbing (enumeration, opening, the process-global test lock); the scriptable phantom device
//! itself (answers, faults, tapes) lives in `n2-testkit` and implements [`Phantom`].

use crate::{Backend, BackendGuard, DevicePath, HidDeviceInfo, Transport, install_backend};
use anyhow::{Result, bail};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

/// A fake device: what enumeration reports and how to open a transport onto it.
pub trait Phantom: Send + Sync {
    /// The enumeration record for this device.
    fn info(&self) -> HidDeviceInfo;
    /// Open a fresh handle. Several handles from one phantom must share its state.
    fn open(&self) -> Result<Box<dyn Transport>>;
}

/// A [`Backend`] serving a fixed set of phantoms.
#[derive(Default)]
pub struct MockBackend {
    devices: Vec<Arc<dyn Phantom>>,
    fail_enumerate: bool,
}

impl MockBackend {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Add a phantom to the bus.
    #[must_use]
    pub fn with(mut self, device: Arc<dyn Phantom>) -> Self {
        self.devices.push(device);
        self
    }

    /// Make `enumerate` fail (an OS-level enumeration error).
    #[must_use]
    pub fn failing_enumeration(mut self) -> Self {
        self.fail_enumerate = true;
        self
    }

    /// Install this bus process-wide until the guard drops. Hold [`test_lock`] first.
    pub fn install(self) -> BackendGuard {
        install_backend(Arc::new(self))
    }
}

impl Backend for MockBackend {
    fn enumerate(&self) -> Result<Vec<HidDeviceInfo>> {
        if self.fail_enumerate {
            bail!("mock bus: enumeration failed");
        }
        Ok(self.devices.iter().map(|d| d.info()).collect())
    }

    fn open_path(&self, path: &DevicePath) -> Result<Box<dyn Transport>> {
        match self.devices.iter().find(|d| &d.info().path == path) {
            Some(d) => d.open(),
            None => bail!("mock bus: no device at {:?} (unplugged?)", path.as_os_str()),
        }
    }
}

static TEST_LOCK: Mutex<()> = Mutex::new(());

/// Serialize tests that touch the process-global backend policy. Poison-tolerant.
pub fn test_lock() -> MutexGuard<'static, ()> {
    TEST_LOCK.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::{enumerate, open_path};

    struct Echo(&'static str);
    impl Transport for Echo {
        fn set_feature(&self, _: &[u8]) -> Result<()> {
            Ok(())
        }
        fn get_feature(&self, b: &mut [u8]) -> Result<usize> {
            Ok(b.len())
        }
    }
    impl Phantom for Echo {
        fn info(&self) -> HidDeviceInfo {
            HidDeviceInfo {
                vid: 0x1532,
                pid: 1,
                usage_page: 0xff00,
                usage: 2,
                feature_len: 91,
                input_len: 0,
                output_len: 0,
                path: DevicePath::from_native(self.0),
                product: self.0.into(),
            }
        }
        fn open(&self) -> Result<Box<dyn Transport>> {
            Ok(Box::new(Echo(self.0)))
        }
    }

    #[test]
    fn bus_enumerates_and_opens_by_path_and_rejects_unknown() {
        let _l = test_lock();
        let _g = MockBackend::new()
            .with(Arc::new(Echo("a")))
            .with(Arc::new(Echo("b")))
            .install();
        let found = enumerate().unwrap();
        assert_eq!(
            found.iter().map(|d| d.product.as_str()).collect::<Vec<_>>(),
            ["a", "b"]
        );
        assert!(open_path(&DevicePath::from_native("b")).is_ok());
        let err = open_path(&DevicePath::from_native("zzz")).err().unwrap();
        assert!(err.to_string().contains("no device"));
    }

    #[test]
    fn failing_enumeration_surfaces_an_error() {
        let _l = test_lock();
        let _g = MockBackend::new().failing_enumeration().install();
        assert!(enumerate().is_err());
    }
}
