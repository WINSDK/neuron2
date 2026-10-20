//! [`WriteGate`]: the SINGLE entry point for hardware writes.
//!
//! Every write is: not paused -> custody (device mode) -> VOLATILE first -> read-back verify ->
//! optional persist (itself verified). No other crate can issue a setter opcode: every read path
//! refuses setters, and the one setter path (`Device::exec_setter`) is crate-private and called
//! only from this module, so outside `n2-device` the gate is the only way to the wire (a compiler
//! guarantee, not a convention). Even `exec_setter` admits only opcodes the protocol ledger or the
//! device's own `[lighting]` block names.
//!
//! The rule is pinned by the compiler: another crate can name the read path but not the setter
//! path.
//!
//! ```
//! let _read = n2_device::Device::exec_dynamic;
//! ```
//!
//! ```compile_fail
//! let _setter = n2_device::Device::exec_setter; // private method
//! ```
//!
//! ```compile_fail
//! use n2_device::device::SetterCall; // private struct
//! ```
//!
//! The gate also distrusts the device definition: a definition names a setter command only to say the
//! device HAS it; the opcode that goes on the wire must equal the ledger's, so a typo'd or hostile
//! definition cannot redirect `set_dpi` at some other command. Unknown commands stay gated.

pub mod lightwire;
pub mod payload;

use crate::device::SetterCall;
use crate::{ButtonRecord, Device, read};
use anyhow::{Context, Result, bail, ensure};
use lightwire::LightReport;
use n2_data::ledger::{self, Op};
use n2_data::{
    ButtonSlot, Capability, CommandSpec, DeviceDef, DpiStage, ErrorKind, LightingDef,
    LightingProtocol, Rgb, Store, Subject,
};
use n2_wire::hex::to_hex_spaced;
use std::cell::Cell;
use std::sync::atomic::{AtomicBool, Ordering};

static PAUSED: AtomicBool = AtomicBool::new(false);

/// Process-wide writes kill-switch (`--safe`). Reads are never gated.
pub fn set_writes_paused(paused: bool) {
    PAUSED.store(paused, Ordering::SeqCst);
}

/// Whether writes are paused.
#[must_use]
pub fn writes_paused() -> bool {
    PAUSED.load(Ordering::SeqCst)
}

/// The planes a write must land on, in order: volatile always first, persist only when asked.
fn planes(store: Store) -> &'static [Store] {
    match store {
        Store::Volatile => &[Store::Volatile],
        Store::Persist => &[Store::Volatile, Store::Persist],
    }
}

/// A gated, verified writer bound to one open device.
pub struct WriteGate<'a> {
    device: &'a Device,
    /// Custody (device mode) memo: the first write round-trips the mode, later ones are free.
    custody: Cell<bool>,
    /// The mode to put back when the gate is dropped: set only when THIS gate switched a
    /// `Driver`-custody device into driver mode (which disables its onboard functions).
    restore: Cell<Option<u8>>,
}

impl Drop for WriteGate<'_> {
    /// Release driver custody this gate took: return the device to the mode it was in, so a
    /// `Driver`-custody device does not stay in driver mode (onboard functions off) after a write.
    /// Best effort: a drop cannot report an error, and a paused gate writes nothing.
    fn drop(&mut self) {
        if let Some(mode) = self.restore.take()
            && !writes_paused()
        {
            let _ = self.write_mode(mode);
        }
    }
}

impl<'a> WriteGate<'a> {
    /// Bind to `device`. Fails when writes are paused. Touches no hardware.
    pub fn new(device: &'a Device) -> Result<Self> {
        ensure!(
            !writes_paused(),
            ErrorKind::Paused.error("writes are paused (--safe)")
        );
        Ok(WriteGate {
            device,
            custody: Cell::new(false),
            restore: Cell::new(None),
        })
    }

    /// The bound device (read access).
    #[must_use]
    pub fn device(&self) -> &Device {
        self.device
    }

    /// The bound device's definition.
    fn def(&self) -> &DeviceDef {
        &self.device.def
    }

    /// The definition's `[lighting]` block, or an error when it has none.
    fn lighting(&self) -> Result<&LightingDef> {
        self.def()
            .lighting
            .as_ref()
            .context("device has no lighting block")
    }

    // ── gate plumbing ─────────────────────────────────────────────────────────────────────────

    /// Start of every write: the kill-switch is re-checked (it may have flipped since `new`) and
    /// custody is taken.
    fn begin(&self) -> Result<()> {
        ensure!(
            !writes_paused(),
            ErrorKind::Paused.error("writes are paused (--safe)")
        );
        self.take_custody()
    }

    /// The definition's command for ledger opcode `op` (looked up by the op's name), which must
    /// exist and carry exactly the ledger opcode. A definition names a command only to say the
    /// device has it.
    fn spec(&self, op: &Op) -> Result<&CommandSpec> {
        let def = self.def();
        let c = self.named(op.name)?;
        ensure!(
            (c.class, c.id) == (op.class, op.id),
            "'{}' definition maps '{}' to {:#04x}/{:#04x}, not the protocol's {:#04x}/{:#04x}; refusing",
            def.name,
            op.name,
            c.class,
            c.id,
            op.class,
            op.id
        );
        Ok(c)
    }

    /// The definition's command `name` (no ledger opcode to check: e.g. `lighting_state`).
    fn named(&self, name: &str) -> Result<&CommandSpec> {
        let def = self.def();
        def.command(name).with_context(|| {
            ErrorKind::Unsupported.error(format!("device '{}' has no '{name}' command", def.name))
        })
    }

    /// Issue a ledger setter with `args`.
    fn send(&self, op: Op, args: &[u8]) -> Result<()> {
        self.device
            .exec_setter(&SetterCall {
                tx: None,
                class: op.class,
                id: op.id,
                size: op.size,
                args,
            })
            .map(|_| ())
    }

    /// Put the device in the mode its custody policy needs for host writes. Memoized per gate.
    fn take_custody(&self) -> Result<()> {
        if self.custody.get() {
            return Ok(());
        }
        let prior = read::device_mode(self.device).ok();
        match self.def().custody {
            n2_data::Custody::Driver if prior != Some(ledger::MODE_DRIVER) => {
                self.write_mode(ledger::MODE_DRIVER)?;
                // An unreadable prior mode is taken to be the firmware default.
                self.restore.set(Some(prior.unwrap_or(ledger::MODE_NORMAL)));
            }
            n2_data::Custody::Firmware if prior == Some(ledger::MODE_DRIVER) => {
                self.write_mode(ledger::MODE_NORMAL)?;
            }
            _ => {}
        }
        self.custody.set(true);
        Ok(())
    }

    /// Switch the device mode and verify it by reading the mode back.
    fn write_mode(&self, mode: u8) -> Result<()> {
        self.send(ledger::DEVICE_MODE_SET, &[mode, 0x00])
            .context("device-mode switch was not accepted")?;
        let got = read::device_mode(self.device).context("device-mode read-back failed")?;
        ensure!(
            got == mode,
            ErrorKind::VerifyFailed.error(format!(
                "VERIFY FAILED on device mode: wrote {mode:#04x} but device reports {got:#04x}"
            ))
        );
        Ok(())
    }

    // ── custody ───────────────────────────────────────────────────────────────────────────────

    /// Explicitly switch the device mode (`0x00` firmware, `0x03` driver), verified.
    pub fn set_device_mode(&self, mode: u8) -> Result<()> {
        ensure!(
            !writes_paused(),
            ErrorKind::Paused.error("writes are paused (--safe)")
        );
        ensure!(
            mode == ledger::MODE_NORMAL || mode == ledger::MODE_DRIVER,
            "device mode {mode:#04x} is not 0x00 (firmware) or 0x03 (driver)"
        );
        self.write_mode(mode)?;
        self.custody.set(true);
        // An explicit mode choice is the caller's; the gate does not undo it on drop.
        self.restore.set(None);
        Ok(())
    }

    /// Return the device to firmware (normal) mode now: re-enables onboard buttons and the
    /// firmware's own wake-restore. Dropping a gate that took driver custody does this too.
    pub fn release_custody(&self) -> Result<()> {
        ensure!(
            !writes_paused(),
            ErrorKind::Paused.error("writes are paused (--safe)")
        );
        self.write_mode(ledger::MODE_NORMAL)?;
        self.restore.set(None);
        Ok(())
    }

    // ── DPI ───────────────────────────────────────────────────────────────────────────────────

    /// Set the active DPI. Volatile first, verified by read-back on the plane written; `Persist`
    /// then writes the onboard plane and verifies that too.
    pub fn set_dpi(&self, x: u16, y: u16, store: Store) -> Result<()> {
        payload::check_dpi(x, y)?;
        self.require(Capability::SetDpi)?;
        self.require(Capability::Dpi)?;
        self.begin()?;
        for &plane in planes(store) {
            self.send(ledger::DPI_SET, &payload::dpi_args(x, y, plane))
                .with_context(|| format!("DPI write ({plane:?} plane) was not accepted"))?;
            let got = read::dpi_in(self.device, plane)
                .with_context(|| format!("DPI read-back ({plane:?}) failed"))?;
            ensure!(got == (x, y), ErrorKind::VerifyFailed.error(format!("VERIFY FAILED on DPI ({plane:?} plane): wrote {x} x {y} but device reports {} x {}; write NOT trusted", got.0, got.1)));
        }
        Ok(())
    }

    /// Replace the DPI stage list; `active` is a 0-based index (clamped to the last stage). The
    /// active stage becomes the live DPI (firmware behaviour). Verified against the `04/86` read-back
    /// of the plane written.
    pub fn set_dpi_stages(&self, stages: &[DpiStage], active: u8, store: Store) -> Result<()> {
        // Built BEFORE anything touches the wire, so a table the device could never accept (empty,
        // too long, out of range) fails without having written.
        payload::build_dpi_stages_payload(stages, active, store)?;
        self.require(Capability::SetDpiStages)?;
        let getter = self
            .require(Capability::DpiStages)
            .and_then(|()| self.spec(&ledger::DPI_STAGES_ACTIVE_GET))
            .context(
            "no read-back for the configured stage list (0x04/0x86); refusing an unverifiable stage write",
        )?;
        self.begin()?;
        for &plane in planes(store) {
            let body = payload::build_dpi_stages_payload(stages, active, plane)?;
            self.send(ledger::DPI_STAGES_SET, &body).with_context(|| {
                format!("DPI-stage write (0x04/0x06, {plane:?} plane) was not accepted")
            })?;
            let got = self
                .device
                .exec_dynamic(getter.class, getter.id, getter.size, &[plane.byte()])
                .context("stage-table read-back (0x04/0x86) failed")?;
            // The plane byte is not part of the compare (the getter echoes the requested plane);
            // the active index, count and every stage record are.
            let expect = &body[1..];
            ensure!(got.get(1..=expect.len()) == Some(expect), ErrorKind::VerifyFailed.error(format!("VERIFY FAILED on DPI stages ({plane:?} plane): wrote {} but device reports {}; write NOT trusted", to_hex_spaced(expect), got.get(1..=expect.len()).map_or_else(String::new, to_hex_spaced))));
        }
        Ok(())
    }

    // ── polling ───────────────────────────────────────────────────────────────────────────────

    /// Set the polling rate in Hz and return the rate the device now reports (read back from the
    /// getter the write went through, so callers need not read again). 125/250/500/1000 use
    /// the legacy divisor; 2000/4000/8000 need the hi-res command. Only exact tiers are accepted
    /// (no silent snapping). Verified by read-back.
    pub fn set_polling_hz(&self, hz: u32) -> Result<u32> {
        let def = self.def();
        let legacy = def.supports(Capability::SetPolling) && def.supports(Capability::Polling);
        let hires = def.supports(Capability::SetPolling2) && def.supports(Capability::Polling2);
        let use_legacy = hz <= 1000 && legacy;
        if !use_legacy && !hires {
            if hz > 1000 {
                bail!(ErrorKind::Unsupported.error(format!(
                    "{hz} Hz needs a hi-res polling device; '{}' supports at most 1000 Hz",
                    def.name
                )));
            }
            bail!(
                ErrorKind::Unsupported
                    .error(format!("device '{}' cannot set its polling rate", def.name))
            );
        }
        let got = if use_legacy {
            let div = payload::polling_divisor(hz).with_context(|| {
                ErrorKind::BadInput(Subject::PollingRate).error(format!(
                    "{hz} Hz is not a polling tier (125, 250, 500, 1000)"
                ))
            })?;
            self.require(Capability::SetPolling)?;
            self.require(Capability::Polling)?;
            self.begin()?;
            self.send(ledger::POLLING_SET, &[div])
                .context("polling write (0x00/0x05) was not accepted")?;
            let got = read::polling_hz(self.device).context("polling read-back failed")?;
            ensure!(got == hz, ErrorKind::VerifyFailed.error(format!("VERIFY FAILED on polling rate: wrote {hz} Hz but device reports {got} Hz; write NOT trusted")));
            got
        } else {
            let code = payload::polling2_code(hz).with_context(|| {
                ErrorKind::BadInput(Subject::PollingRate).error(format!(
                    "{hz} Hz is not a hi-res polling tier (125, 250, 500, 1000, 2000, 4000, 8000)"
                ))
            })?;
            self.require(Capability::SetPolling2)?;
            self.require(Capability::Polling2)?;
            self.begin()?;
            self.send(ledger::POLLING2_SET, &[0x00, code])
                .context("hi-res polling write (0x00/0x40) was not accepted")?;
            let got =
                read::polling_hz_hires(self.device).context("hi-res polling read-back failed")?;
            ensure!(got == hz, ErrorKind::VerifyFailed.error(format!("VERIFY FAILED on hi-res polling: wrote {hz} Hz but device reports {got} Hz; write NOT trusted")));
            got
        };
        Ok(got)
    }

    // ── brightness ────────────────────────────────────────────────────────────────────────────

    /// Set lighting brightness (0..=100). Matrix boards use the top-level command and honour
    /// `store`; legacy boards write through their `[lighting]` block, whose own varstore prefix is
    /// verified (`store` does not apply there). Verified by read-back of the exact prefix written.
    pub fn set_brightness(&self, pct: u8, store: Store) -> Result<()> {
        ensure!(pct <= 100, "brightness {pct} is not a percentage (0..=100)");
        let def = self.def();
        ensure!(
            def.has_command(ledger::BRIGHTNESS_GET.name),
            "brightness write on '{}' has no read-back getter",
            def.name
        );
        let level = payload::brightness_level(pct);
        if def.has_command(ledger::BRIGHTNESS_SET.name) {
            self.spec(&ledger::BRIGHTNESS_SET)?;
            self.spec(&ledger::BRIGHTNESS_GET)?;
            self.begin()?;
            for &plane in planes(store) {
                let prefix = [plane.byte(), read::MATRIX_BRIGHTNESS_REGION];
                self.send(ledger::BRIGHTNESS_SET, &[prefix[0], prefix[1], level])
                    .with_context(|| {
                        format!("brightness write ({plane:?} plane) was not accepted")
                    })?;
                self.verify_brightness(prefix, level)?;
            }
            return Ok(());
        }
        let spec = def
            .lighting
            .as_ref()
            .and_then(|l| l.brightness.as_ref())
            .with_context(|| format!("device '{}' has no brightness write path", def.name))?;
        ensure!(
            spec.args.len() == 2,
            "brightness write on '{}' has an invalid verification prefix",
            def.name
        );
        self.begin()?;
        let prefix = [spec.args[0], spec.args[1]];
        let call = LightReport {
            class: spec.class,
            id: spec.id,
            args: vec![prefix[0], prefix[1], level],
            tx: spec.transaction_id,
            size: Some(spec.size),
        };
        ensure!(
            call.is_valid(),
            "lighting brightness command {:#04x}/{:#04x} is not a lighting opcode",
            spec.class,
            spec.id
        );
        self.device
            .exec_setter(&call.to_call())
            .context("brightness write was not accepted")?;
        self.verify_brightness(prefix, level)
    }

    fn verify_brightness(&self, prefix: [u8; 2], level: u8) -> Result<()> {
        let got = self
            .device
            .run_args("brightness", &prefix)
            .context("brightness read-back failed")?;
        ensure!(got[..3] == [prefix[0], prefix[1], level], ErrorKind::VerifyFailed.error(format!("VERIFY FAILED on brightness: wrote varstore {:#04x}, region {:#04x}, level {level} but device reports \
             varstore {:#04x}, region {:#04x}, level {:#04x}; write NOT trusted", prefix[0], prefix[1], got[0], got[1], got[2])));
        Ok(())
    }

    // ── buttons ───────────────────────────────────────────────────────────────────────────────

    /// The button profiles a button write on `store` lands in, in order, like every other write's
    /// planes: `Volatile` is the live direct profile only; `Persist` is the live profile, then the
    /// device's persist slot ([`read::button_persist_slot`]: its active onboard profile). Resolved
    /// BEFORE anything is written, so a device that declares no onboard slots, or whose active slot
    /// cannot be read, refuses a persisted write without touching the wire.
    pub fn button_slots(&self, store: Store) -> Result<Vec<ButtonSlot>> {
        ensure!(
            !writes_paused(),
            ErrorKind::Paused.error("writes are paused (--safe)")
        );
        self.require(Capability::ButtonFunction)?;
        match store {
            Store::Volatile => Ok(vec![ButtonSlot::Direct]),
            Store::Persist => Ok(vec![
                ButtonSlot::Direct,
                read::button_persist_slot(self.device)?,
            ]),
        }
    }

    /// Write one button's function record into exactly `slot` (`02/0C` with the slot's profile
    /// byte) and verify it against the `02/8C` read-back of that same slot. The button must be one
    /// the definition lists, and an onboard slot one it declares (`onboard_profiles`). No commit or
    /// profile-switch step exists in the protocol: the onboard slot is addressed directly, and the
    /// active profile is left as it is. How far onboard-slot writes are proven on hardware is
    /// [`ledger::BUTTON_ONBOARD_WRITE`]; the read-back verify runs either way.
    pub fn write_button(&self, button: u8, record: ButtonRecord, slot: ButtonSlot) -> Result<()> {
        let def = self.def();
        self.require(Capability::ButtonFunction)?;
        ensure!(
            def.button(button).is_some(),
            ErrorKind::BadInput(Subject::Button).error(format!(
                "'{}' lists no firmware-assignable button {button:#04x}",
                def.name
            ))
        );
        ensure!(
            def.has_button_slot(slot),
            ErrorKind::BadInput(Subject::Button).error(if def.onboard_profiles == 0 {
                format!(
                    "'{}' declares no onboard button profiles; {slot} does not exist",
                    def.name
                )
            } else {
                format!(
                    "'{}' has onboard button slots 1..={}; {slot} does not exist",
                    def.name, def.onboard_profiles
                )
            })
        );
        ensure!(
            record.0[1] <= 5,
            "button record length {} exceeds its 5 data bytes",
            record.0[1]
        );
        self.begin()?;
        let mut args = [0u8; 10];
        args[..3].copy_from_slice(&[slot.byte(), button, 0x00]);
        args[3..].copy_from_slice(&record.0);
        self.send(ledger::BUTTON_FUNCTION_SET, &args)
            .with_context(|| {
                format!("button {button:#04x} write to the {slot} (0x02/0x0C) was not accepted")
            })?;
        let got = read::button_function(self.device, slot, button, false)
            .with_context(|| format!("button read-back from the {slot} (0x02/0x8C) failed"))?;
        ensure!(got == record, ErrorKind::VerifyFailed.error(format!("VERIFY FAILED on button {button:#04x} ({slot}): wrote {:02x?} but device reports {:02x?}; write NOT trusted", record.0, got.0)));
        Ok(())
    }

    // ── lighting ──────────────────────────────────────────────────────────────────────────────

    /// Paint one static colour on the whole device (the native `static` effect). Verified against the
    /// `lighting_state` getter. `Persist` writes the matrix varstore after the volatile write; the
    /// legacy dialect has no onboard storage, so persisting there is refused.
    pub fn set_static_colour(&self, colour: Rgb, store: Store) -> Result<()> {
        self.require(Capability::Lighting)?;
        let l = self.lighting()?;
        ensure!(store == Store::Volatile || l.protocol == LightingProtocol::Matrix, ErrorKind::Unsupported.error(format!("'{}' has no onboard lighting storage; static colour is volatile-only on this device", self.def().name)));
        let id = *l.effects.get("static").with_context(|| {
            ErrorKind::Unsupported
                .error(format!("'{}' has no native static effect", self.def().name))
        })?;
        self.require_lighting_state()?;
        self.begin()?;
        for &plane in planes(store) {
            let rep = lightwire::static_report(l, colour, plane.is_persist())
                .context("no static report")?;
            self.send_light(&rep).with_context(|| {
                format!("static colour write ({plane:?} plane) was not accepted")
            })?;
            self.verify_lit(id)?;
        }
        Ok(())
    }

    /// Paint a row-major `rows x cols` frame (one colour per LED) through the custom-frame path,
    /// then display it and verify the device switched to the custom-frame effect. Volatile only.
    pub fn write_frame(&self, frame: &[Rgb]) -> Result<()> {
        self.require(Capability::Lighting)?;
        let l = self.lighting()?;
        ensure!(
            l.custom_frame.is_some(),
            ErrorKind::Unsupported
                .error(format!("'{}' has no custom-frame command", self.def().name))
        );
        ensure!(
            frame.len() == l.led_count(),
            "frame has {} colours but '{}' has {} LEDs",
            frame.len(),
            self.def().name,
            l.led_count()
        );
        let rows = lightwire::frame_reports(l, frame);
        ensure!(
            rows.len() == usize::from(l.rows),
            "could not build a custom-frame report for every row"
        );
        self.require_lighting_state()?;
        self.begin()?;
        for r in &rows {
            self.send_light(r)
                .context("custom-frame row write was not accepted")?;
        }
        self.send_light(&lightwire::custom_display_report(l))
            .context("custom-frame display was not accepted")?;
        self.verify_lit(l.custom_id)
    }

    fn send_light(&self, rep: &LightReport) -> Result<()> {
        ensure!(
            rep.is_valid(),
            "lighting report {:#04x}/{:#04x} is not a valid lighting command",
            rep.class,
            rep.id
        );
        self.device.exec_setter(&rep.to_call()).map(|_| ())
    }

    /// A lighting write must be verifiable BEFORE it is made.
    fn require_lighting_state(&self) -> Result<()> {
        self.named("lighting_state")
            .map(|_| ())
            .context("no lighting-state getter to verify a lighting write against; refusing")
    }

    /// Did the last lighting write land? MATRIX state is `[varstore, led, effect, ...]`: the effect
    /// byte is compared exactly. LEGACY state has no clean effect byte, so verification is COARSE:
    /// an all-zero state means nothing is lit (the write no-op'd); any nonzero byte means it did.
    /// The dialect comes from the definition's `[lighting] protocol`, not from the getter's class.
    fn verify_lit(&self, expected_effect: u8) -> Result<()> {
        let protocol = self.lighting()?.protocol;
        let cmd = self.named("lighting_state")?;
        let got = self
            .device
            .exec(cmd)
            .context("lighting-state read-back failed")?;
        let landed = match protocol {
            LightingProtocol::Matrix => got[2] == expected_effect,
            LightingProtocol::Legacy => got[..usize::from(cmd.size).clamp(1, got.len())]
                .iter()
                .any(|&b| b != 0),
        };
        ensure!(landed, ErrorKind::VerifyFailed.error(format!("VERIFY FAILED on lighting: the device does not report effect {expected_effect:#04x}; write NOT trusted")));
        Ok(())
    }

    /// The device supports `cap`, and every opcode `cap` needs ([`Capability::ops`]) is defined
    /// with exactly the ledger's opcode.
    fn require(&self, cap: Capability) -> Result<()> {
        let def = self.def();
        ensure!(
            def.supports(cap),
            ErrorKind::Unsupported.error(format!(
                "device '{}' does not support {}",
                def.name,
                cap.label()
            ))
        );
        for op in cap.ops() {
            self.spec(op)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod gate_tests;
