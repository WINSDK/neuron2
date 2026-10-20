//! Fixtures every test crate needs: a scratch directory, a drop guard, and a phantom Naga whose
//! writable registers behave like the firmware's.

use crate::MockDevice;
use n2_data::ledger::{
    BRIGHTNESS_GET, BRIGHTNESS_SET, BUTTON_FUNCTION_GET, BUTTON_FUNCTION_SET, DEVICE_MODE_GET,
    DEVICE_MODE_SET, DPI_GET, DPI_SET, DPI_STAGES_ACTIVE_GET, DPI_STAGES_SET, ONBOARD_PROFILE_GET,
    Op, POLLING_GET, POLLING_SET,
};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

/// A scratch directory (created, unique per process and call), removed on drop. Pin it with
/// `n2_fs::RunDirPin` to sandbox the data directory.
pub struct TempDir(PathBuf);

impl TempDir {
    #[must_use]
    pub fn new(tag: &str) -> Self {
        static N: AtomicU32 = AtomicU32::new(0);
        let p = std::env::temp_dir().join(format!(
            "n2test-{tag}-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = std::fs::remove_dir_all(&p);
        let _ = std::fs::create_dir_all(&p);
        TempDir(p)
    }

    #[must_use]
    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Runs a closure when dropped, even if the test panics (e.g. to un-pause the global write
/// kill-switch: `let _u = on_drop(|| set_writes_paused(false));`).
pub struct OnDrop(Option<Box<dyn FnOnce()>>);

impl Drop for OnDrop {
    fn drop(&mut self) {
        if let Some(f) = self.0.take() {
            f();
        }
    }
}

/// See [`OnDrop`].
#[must_use]
pub fn on_drop(f: impl FnOnce() + 'static) -> OnDrop {
    OnDrop(Some(Box::new(f)))
}

/// `(setter, getter, key length)` of every register the curated Naga V2 Pro writes, taken from
/// the protocol ledger: the setter's args become visible to the getter, kept per the first
/// `key length` argument bytes (1 = per plane, 2 = per `[plane, region]`, 3 = per
/// `[profile, button, shift]`) like the firmware. The matrix lighting effect (`0F/02` -> `0F/82`)
/// is the definition's, not the ledger's.
const NAGA_REGISTERS: &[(Op, Op, usize)] = &[
    (DPI_SET, DPI_GET, 1),
    (DPI_STAGES_SET, DPI_STAGES_ACTIVE_GET, 1),
    (POLLING_SET, POLLING_GET, 0),
    (BRIGHTNESS_SET, BRIGHTNESS_GET, 2),
    (BUTTON_FUNCTION_SET, BUTTON_FUNCTION_GET, 3),
    (DEVICE_MODE_SET, DEVICE_MODE_GET, 0),
];

/// A phantom Naga (pid `0xA7`) whose every writable register is a stateful set/get pair, so the
/// gate's read-back verification runs for real; the custom-frame row command is acknowledged.
/// Button functions are kept per `[profile, button, shift]`, so the direct profile and each onboard
/// slot are independent registers. The active onboard profile (`05/84`) answers slot 1
/// ([`NAGA_ACTIVE_SLOT`]). Nothing else is seeded: a getter answers only after its setter ran
/// (seed with `seeding`).
#[must_use]
pub fn naga_phantom() -> MockDevice {
    let mut m = MockDevice::razer(0xA7, "Naga");
    for (set, get, key) in NAGA_REGISTERS {
        let (s, g) = ((set.class, set.id), (get.class, get.id));
        m = if *key == 0 {
            m.stateful(s, g)
        } else {
            m.stateful_keyed(s, g, *key)
        };
    }
    m.stateful((0x0F, 0x02), (0x0F, 0x82))
        .answering(0x0F, 0x03, &[])
        .answering(
            ONBOARD_PROFILE_GET.class,
            ONBOARD_PROFILE_GET.id,
            &[NAGA_ACTIVE_SLOT],
        )
}

/// The active onboard profile slot [`naga_phantom`] reports.
pub const NAGA_ACTIVE_SLOT: u8 = 1;

/// [`naga_phantom`], shared.
#[must_use]
pub fn naga() -> Arc<MockDevice> {
    Arc::new(naga_phantom())
}
