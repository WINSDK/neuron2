//! Typed READ decoders. These hold the semantics of a reply; the command codes come from the
//! device definition, so they generalize across devices exposing the same capability. Nothing in
//! here writes: every call is a getter.

use crate::Device;
use anyhow::{Result, bail, ensure};
use n2_data::ledger;
use n2_data::{ButtonSlot, DpiStage, ErrorKind, Store};
use n2_wire::ARGS_LEN;

/// Per-stage record stride in the DPI stage table body: `{stage_id, X_hi, X_lo, Y_hi, Y_lo, 0, 0}`.
pub const DPI_STAGE_STRIDE: usize = 7;
/// Size of the DPI stage table payload (header `[store, active, count]` + five 7-byte records).
pub const DPI_STAGES_SIZE: u8 = 0x26;
/// The most stages the firmware table holds.
pub const MAX_DPI_STAGES: usize = (DPI_STAGES_SIZE as usize - 3) / DPI_STAGE_STRIDE;

/// What a button does in firmware: the 7-byte function record `[category, len, data x5]`, the tail
/// of the `02/0C` payload. This crate moves the bytes; constructors for meaningful records live with
/// the bindings crate.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ButtonRecord(pub [u8; 7]);

/// The record IS its bytes (hex dumps, payload building take it as a byte slice).
impl AsRef<[u8]> for ButtonRecord {
    fn as_ref(&self) -> &[u8] {
        &self.0
    }
}

/// Firmware version, e.g. `1.02`.
pub fn firmware(dev: &Device) -> Result<String> {
    let a = dev.run(ledger::FIRMWARE_VERSION.name)?;
    Ok(format!("{}.{:02}", a[0], a[1]))
}

/// The unit serial: the leading run of printable ASCII.
pub fn serial(dev: &Device) -> Result<String> {
    Ok(printable_prefix(&dev.run(ledger::SERIAL.name)?))
}

/// The leading run of printable ASCII in a reply body (how serial strings are framed).
pub(crate) fn printable_prefix(a: &[u8]) -> String {
    a.iter()
        .take_while(|&&b| (0x20..0x7F).contains(&b))
        .map(|&b| char::from(b))
        .collect()
}

/// Battery charge as a percentage (the device reports 0..=255 in byte 1).
pub fn battery_percent(dev: &Device) -> Result<u8> {
    let a = dev.run(ledger::BATTERY_LEVEL.name)?;
    Ok(((u32::from(a[1]) * 100 + 127) / 255) as u8)
}

/// `(percent, charging)`; a device without a charging getter (or whose charging read fails)
/// reads as not charging.
pub fn battery(dev: &Device) -> Result<(u8, bool)> {
    let pct = battery_percent(dev)?;
    let charging =
        dev.def.has_command(ledger::CHARGING_STATUS.name) && charging(dev).unwrap_or(false);
    Ok((pct, charging))
}

/// Whether the device is charging (byte 1 of `07/84`).
pub fn charging(dev: &Device) -> Result<bool> {
    Ok(dev.run(ledger::CHARGING_STATUS.name)?[1] != 0)
}

/// The device mode byte (`0x00` firmware, `0x03` driver).
pub fn device_mode(dev: &Device) -> Result<u8> {
    Ok(dev.exec_dynamic(
        ledger::DEVICE_MODE_GET.class,
        ledger::DEVICE_MODE_GET.id,
        ledger::DEVICE_MODE_GET.size,
        &[],
    )?[0])
}

/// Current sensitivity `(x, y)`, from the volatile plane.
pub fn dpi(dev: &Device) -> Result<(u16, u16)> {
    dpi_in(dev, Store::Volatile)
}

/// Current sensitivity `(x, y)` from the given plane. Reply: `[varstore, X_hi, X_lo, Y_hi, Y_lo]`.
pub fn dpi_in(dev: &Device, store: Store) -> Result<(u16, u16)> {
    let a = dev.run_args(ledger::DPI_GET.name, &[store.byte()])?;
    ensure!(
        a[0] == store.byte(),
        "DPI read asked the {store:?} plane but the device answered varstore {:#04x}",
        a[0]
    );
    Ok((
        u16::from_be_bytes([a[1], a[2]]),
        u16::from_be_bytes([a[3], a[4]]),
    ))
}

/// The configured DPI stage list and which stage is active.
#[derive(Debug, PartialEq)]
pub struct DpiTable {
    /// 0-based active stage, when the device reported one.
    pub active: Option<u8>,
    pub stages: Vec<DpiStage>,
}

/// Decode a DPI stage-table reply `[varstore, active(1-based), count, {id, X, Y, 0, 0} * count]`.
/// Zero-DPI records (empty hardware slots) are skipped and an out-of-range `count` is clamped to
/// what the buffer holds. A wire 0 in the active byte means "none reported".
#[must_use]
pub fn decode_dpi_table(s: &[u8]) -> DpiTable {
    if s.len() < 3 {
        return DpiTable {
            active: None,
            stages: Vec::new(),
        };
    }
    let active = s.get(1).copied().filter(|&b| b > 0).map(|b| b - 1);
    let mut stages = Vec::new();
    for i in 0..usize::from(s[2]).min(MAX_DPI_STAGES) {
        let off = 3 + i * DPI_STAGE_STRIDE;
        let Some(rec) = s.get(off..off + 5) else {
            break;
        };
        let (x, y) = (
            u16::from_be_bytes([rec[1], rec[2]]),
            u16::from_be_bytes([rec[3], rec[4]]),
        );
        if x > 0 {
            stages.push(DpiStage { x, y });
        }
    }
    DpiTable { active, stages }
}

/// Read the user's CONFIGURED stage list (`04/86`, the def's `dpi_stages_active`) from `store`'s
/// plane. There is no fallback to the `dpi_stages` (`04/83`) hardware slot table: it is a different
/// table, and reporting it as the configured list would be wrong.
pub fn dpi_stages(dev: &Device, store: Store) -> Result<DpiTable> {
    let Some(spec) = dev.def.command(ledger::DPI_STAGES_ACTIVE_GET.name) else {
        bail!(ErrorKind::Unsupported.error(format!(
            "device '{}' has no configured stage-list getter (0x04/0x86)",
            dev.def.name
        )));
    };
    Ok(decode_dpi_table(&dev.exec_dynamic(
        spec.class,
        spec.id,
        DPI_STAGES_SIZE,
        &[store.byte()],
    )?))
}

/// Legacy polling rate in Hz: the device reports a divisor of 1000.
pub fn polling_hz(dev: &Device) -> Result<u32> {
    let div = u32::from(dev.run(ledger::POLLING_GET.name)?[0]);
    Ok(1000u32.checked_div(div).unwrap_or(0))
}

/// Hi-res polling code to Hz (OpenRazer polling2). Unknown codes are 0.
#[must_use]
pub fn polling2_code_to_hz(code: u8) -> u32 {
    match code {
        0x01 => 8000,
        0x02 => 4000,
        0x04 => 2000,
        0x08 => 1000,
        0x10 => 500,
        0x20 => 250,
        0x40 => 125,
        _ => 0,
    }
}

/// Hi-res polling rate, when the device has that command and reports a known code.
#[must_use]
pub fn polling_hz_hires(dev: &Device) -> Option<u32> {
    let hz = polling2_code_to_hz(dev.run(ledger::POLLING2_GET.name).ok()?[0]);
    (hz > 0).then_some(hz)
}

/// The LED region matrix-era brightness is written to and read from (the visible one).
pub const MATRIX_BRIGHTNESS_REGION: u8 = 0x04;

/// The polling rate in Hz: the hi-res getter when the device has it and reports a known code,
/// else the legacy divisor.
pub fn polling_rate(dev: &Device) -> Result<u32> {
    if let Some(hz) = polling_hz_hires(dev) {
        return Ok(hz);
    }
    if !dev.def.has_command(ledger::POLLING_GET.name) {
        bail!(ErrorKind::Unsupported.error(format!(
            "device '{}' cannot report its polling rate",
            dev.def.name
        )));
    }
    polling_hz(dev)
}

/// Lighting brightness as a percentage (reply byte 2 is raw 0..=255), from the getter's own
/// arguments (the live plane on matrix devices).
pub fn brightness_percent(dev: &Device) -> Result<u8> {
    Ok(level_to_percent(dev.run(ledger::BRIGHTNESS_GET.name)?[2]))
}

/// Lighting brightness from `store`'s plane. Matrix devices (a top-level `set_brightness`) keep
/// one value per plane, addressed `[varstore, region]`; a legacy board keeps a single value, so
/// `store` does not apply there and the getter's own arguments are used.
pub fn brightness_percent_in(dev: &Device, store: Store) -> Result<u8> {
    if !dev.def.has_command(ledger::BRIGHTNESS_SET.name) {
        return brightness_percent(dev);
    }
    let a = dev.run_args(
        ledger::BRIGHTNESS_GET.name,
        &[store.byte(), MATRIX_BRIGHTNESS_REGION],
    )?;
    ensure!(
        a[0] == store.byte(),
        "brightness read asked the {store:?} plane but the device answered varstore {:#04x}",
        a[0]
    );
    Ok(level_to_percent(a[2]))
}

fn level_to_percent(level: u8) -> u8 {
    ((u32::from(level) * 100 + 127) / 255) as u8
}

/// The onboard pool accounting (`06/8E`).
pub struct Storage {
    pub max_bytes: u32,
    pub avail_bytes: u32,
    pub recycle_bytes: u32,
    pub max_macros: u8,
}

impl Storage {
    /// Free = immediately available + reclaimable.
    #[must_use]
    pub fn free_bytes(&self) -> u32 {
        self.avail_bytes.saturating_add(self.recycle_bytes)
    }

    #[must_use]
    pub fn used_bytes(&self) -> u32 {
        self.max_bytes.saturating_sub(self.free_bytes())
    }

    #[must_use]
    pub fn pct_remaining(&self) -> u32 {
        (u64::from(self.free_bytes()) * 100)
            .checked_div(u64::from(self.max_bytes))
            .map_or(0, |p| p as u32)
    }
}

/// Read the storage pool: `[vs, MaxMacros, MaxStorage(4 BE), Avail(4 BE), Recycle(4 BE)]`.
pub fn storage(dev: &Device) -> Result<Storage> {
    let a = dev.run(ledger::STORAGE_INFO.name)?;
    Ok(Storage {
        max_macros: a[1],
        max_bytes: u32::from_be_bytes([a[2], a[3], a[4], a[5]]),
        avail_bytes: u32::from_be_bytes([a[6], a[7], a[8], a[9]]),
        recycle_bytes: u32::from_be_bytes([a[10], a[11], a[12], a[13]]),
    })
}

/// Every physical button id the firmware lists (`02/84`: `[count, id ...]`). The opcode is only
/// documented upstream, not hardware-confirmed here.
pub fn button_table(dev: &Device) -> Result<Vec<u8>> {
    let op = ledger::BUTTON_TABLE_GET;
    let a = dev.exec_dynamic(op.class, op.id, 0x20, &[])?;
    let n = usize::from(a[0]).min(ARGS_LEN - 1);
    Ok(a[1..=n].to_vec())
}

/// Read one button's function from `slot` (the volatile direct profile, or onboard 1..=5), on the
/// HyperShift layer or not. The echoed `[profile, button, shift]` header must match.
pub fn button_function(
    dev: &Device,
    slot: ButtonSlot,
    button: u8,
    hypershift: bool,
) -> Result<ButtonRecord> {
    let profile = slot.byte();
    let op = ledger::BUTTON_FUNCTION_GET;
    let shift = u8::from(hypershift);
    let a = dev.exec_dynamic(op.class, op.id, op.size, &[profile, button, shift])?;
    if a[0] != profile || a[1] != button || a[2] != shift {
        bail!(
            "button {button:#04x} read-back echoed {:02x?}, not the button asked for",
            &a[..3]
        );
    }
    let mut r = [0u8; 7];
    r.copy_from_slice(&a[3..10]);
    Ok(ButtonRecord(r))
}

/// The active onboard profile slot (`05/84` -> `args[0]`), checked against the slots the
/// definition declares. Fails when the definition has no `onboard_profile` getter.
pub fn onboard_profile(dev: &Device) -> Result<ButtonSlot> {
    let op = ledger::ONBOARD_PROFILE_GET;
    ensure!(
        dev.def.has_command(op.name),
        ErrorKind::Unsupported.error(format!(
            "'{}' has no active onboard profile getter ('{}')",
            dev.def.name, op.name
        ))
    );
    let a = dev.exec_dynamic(op.class, op.id, op.size, &[])?;
    let slot =
        ButtonSlot::from_byte(a[0]).filter(|s| s.is_onboard() && dev.def.has_button_slot(*s));
    match slot {
        Some(s) => Ok(s),
        None => bail!(
            "'{}' reports active onboard profile {} but declares slots 1..={}; refusing to guess",
            dev.def.name,
            a[0],
            dev.def.onboard_profiles
        ),
    }
}

/// The onboard slot a persisted button write lands in (after the live profile), and the slot a
/// persisted capture reads buttons from: the device's ACTIVE onboard profile (the one the firmware
/// loads at power-up) when the definition has the `onboard_profile` getter, else slot 1 (the
/// firmware's default backing profile). Fails with `Unsupported` when the definition declares no
/// onboard slots, and when the active slot cannot be read: a persisted write never guesses.
pub fn button_persist_slot(dev: &Device) -> Result<ButtonSlot> {
    let def = &dev.def;
    ensure!(
        def.has_button_slot(ButtonSlot::Onboard(1)),
        ErrorKind::Unsupported.error(format!(
            "'{}' declares no onboard button profiles; buttons can only be written to the live profile (drop `persist`)",
            def.name
        ))
    );
    if def.has_command(ledger::ONBOARD_PROFILE_GET.name) {
        onboard_profile(dev).map_err(|e| {
            e.context(ErrorKind::Unsupported.error(format!(
                "cannot tell which onboard profile '{}' uses, so a persisted button write has no target",
                def.name
            )))
        })
    } else {
        Ok(ButtonSlot::Onboard(1))
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::PollPolicy;
    use crate::testutil::{naga_over, widow_over};
    use n2_data::kind_of;
    use n2_testkit::MockDevice;
    use std::sync::Arc;

    #[test]
    fn decodes_the_scalar_reads() {
        let m = Arc::new(
            MockDevice::razer(0xA7, "n")
                .answering(0x00, 0x81, &[1, 2])
                .answering(0x00, 0x82, b"IO1735F09002641\0\0junk")
                .answering(0x07, 0x80, &[0, 128])
                .answering(0x07, 0x84, &[0, 1])
                .answering(0x00, 0x84, &[3, 0])
                .answering(0x04, 0x85, &[0, 0x0F, 0xA0, 0x0F, 0xA0])
                .answering(0x00, 0x85, &[2])
                .answering(0x00, 0xC0, &[0x04])
                .answering(0x0F, 0x84, &[0, 4, 255]),
        );
        let d = naga_over(&m);
        assert_eq!(firmware(&d).unwrap(), "1.02");
        assert_eq!(serial(&d).unwrap(), "IO1735F09002641");
        assert_eq!(battery_percent(&d).unwrap(), 50);
        assert!(charging(&d).unwrap());
        assert_eq!(device_mode(&d).unwrap(), 3);
        assert_eq!(dpi(&d).unwrap(), (4000, 4000));
        assert_eq!(polling_hz(&d).unwrap(), 500);
        assert_eq!(polling_hz_hires(&d), Some(2000));
        assert_eq!(brightness_percent(&d).unwrap(), 100);
    }

    #[test]
    fn battery_and_polling_policies() {
        let m = Arc::new(
            MockDevice::razer(0xA7, "n")
                .answering(0x07, 0x80, &[0, 255])
                .answering(0x07, 0x84, &[0, 1])
                .answering(0x00, 0x85, &[1])
                .answering(0x00, 0xC0, &[0x03]),
        );
        let d = naga_over(&m);
        assert_eq!(battery(&d).unwrap(), (100, true));
        assert_eq!(
            polling_rate(&d).unwrap(),
            1000,
            "unknown hi-res code: legacy divisor"
        );
        let mut def = crate::registry::builtin_def("naga").unwrap();
        def.commands.remove("charging_status");
        def.commands.remove("polling_rate");
        let d = Device::with_transport(def, 0xA7, Box::new(m.handle())).with_poll(PollPolicy::TEST);
        assert_eq!(
            battery(&d).unwrap(),
            (100, false),
            "no charging getter: not charging"
        );
        assert_eq!(
            n2_data::kind_of(&polling_rate(&d).unwrap_err()),
            Some(ErrorKind::Unsupported)
        );
    }

    #[test]
    fn dpi_read_checks_the_plane_it_asked_for() {
        let m =
            Arc::new(MockDevice::razer(0xA7, "n").answering(0x04, 0x85, &[1, 0, 0x64, 0, 0x64]));
        let d = naga_over(&m);
        let e = dpi_in(&d, Store::Volatile).unwrap_err();
        assert!(e.to_string().contains("varstore"), "{e}");
        assert_eq!(dpi_in(&d, Store::Persist).unwrap(), (100, 100));
        assert_eq!(
            m.args_sent(4, 0x85)[1][0],
            1,
            "the plane is passed as the getter argument"
        );
    }

    #[test]
    fn unknown_polling2_code_is_not_a_rate() {
        let m = Arc::new(MockDevice::razer(0xA7, "n").answering(0x00, 0xC0, &[0x03]));
        assert_eq!(polling_hz_hires(&naga_over(&m)), None);
        assert_eq!(polling2_code_to_hz(0x01), 8000);
        assert_eq!(polling2_code_to_hz(0x40), 125);
        let widow = Arc::new(MockDevice::razer(0x221, "k"));
        assert_eq!(
            polling_hz_hires(&widow_over(&widow)),
            None,
            "no polling2 command at all"
        );
    }

    #[test]
    fn dpi_table_decoding_skips_empty_slots_and_clamps() {
        let mut t = vec![0u8; 38];
        t[1] = 2; // 1-based active
        t[2] = 3;
        for (i, (x, y)) in [(800u16, 800u16), (0, 0), (30000, 6400)]
            .into_iter()
            .enumerate()
        {
            let o = 3 + i * 7;
            t[o] = i as u8 + 1;
            t[o + 1..o + 3].copy_from_slice(&x.to_be_bytes());
            t[o + 3..o + 5].copy_from_slice(&y.to_be_bytes());
        }
        let table = decode_dpi_table(&t);
        assert_eq!(table.active, Some(1));
        assert_eq!(
            table.stages,
            vec![DpiStage::symmetric(800), DpiStage { x: 30000, y: 6400 }]
        );
        t[2] = 200; // lying count
        assert_eq!(decode_dpi_table(&t).stages.len(), 2);
        assert_eq!(
            decode_dpi_table(&[]),
            DpiTable {
                active: None,
                stages: vec![]
            }
        );
        t[1] = 0;
        assert_eq!(decode_dpi_table(&t).active, None);
        assert_eq!(MAX_DPI_STAGES, 5);
    }

    #[test]
    fn dpi_stages_reads_the_configured_list_from_the_asked_plane() {
        let mut body = vec![0u8, 1, 2];
        body.extend_from_slice(&[
            1, 0x03, 0x20, 0x03, 0x20, 0, 0, 2, 0x75, 0x30, 0x75, 0x30, 0, 0,
        ]);
        let m = Arc::new(MockDevice::razer(0xA7, "n").answering(0x04, 0x86, &body));
        let t = dpi_stages(&naga_over(&m), Store::Persist).unwrap();
        assert_eq!(t.active, Some(0));
        assert_eq!(
            t.stages,
            vec![DpiStage::symmetric(800), DpiStage::symmetric(30000)]
        );
        assert_eq!(m.args_sent(4, 0x86)[0][0], 1);
    }

    #[test]
    fn dpi_stages_never_reads_the_hardware_slot_table_instead() {
        let m = Arc::new(MockDevice::razer(0xA7, "n").answering(0x04, 0x83, &[0, 1, 1]));
        let mut def = crate::registry::builtin_def("naga").unwrap();
        def.commands.remove("dpi_stages_active");
        let d = Device::with_transport(def, 0xA7, Box::new(m.handle()));
        let e = dpi_stages(&d, Store::Volatile).unwrap_err();
        assert_eq!(kind_of(&e), Some(ErrorKind::Unsupported), "{e:#}");
        assert!(m.asked().is_empty());
    }

    #[test]
    fn storage_and_button_reads() {
        let mut info = vec![0u8, 8];
        info.extend_from_slice(&1000u32.to_be_bytes());
        info.extend_from_slice(&300u32.to_be_bytes());
        info.extend_from_slice(&100u32.to_be_bytes());
        let m = Arc::new(
            MockDevice::razer(0xA7, "n")
                .answering(0x06, 0x8E, &info)
                .answering(0x02, 0x84, &[3, 0x40, 0x41, 0x42])
                .answering(0x02, 0x8C, &[0, 0x40, 0, 2, 1, 0, 0x1E, 0, 0, 0]),
        );
        let d = naga_over(&m);
        let s = storage(&d).unwrap();
        assert_eq!(
            (
                s.max_bytes,
                s.free_bytes(),
                s.used_bytes(),
                s.pct_remaining(),
                s.max_macros
            ),
            (1000, 400, 600, 40, 8)
        );
        assert_eq!(button_table(&d).unwrap(), vec![0x40, 0x41, 0x42]);
        let r = button_function(&d, ButtonSlot::Direct, 0x40, false).unwrap();
        assert_eq!(r, ButtonRecord([2, 1, 0, 0x1E, 0, 0, 0]));
        let e = button_function(&d, ButtonSlot::Direct, 0x41, false).unwrap_err();
        assert!(e.to_string().contains("not the button asked for"), "{e}");
        assert_eq!(
            Storage {
                max_bytes: 0,
                avail_bytes: 0,
                recycle_bytes: 0,
                max_macros: 0
            }
            .pct_remaining(),
            0
        );
    }

    #[test]
    fn the_persist_slot_is_the_active_onboard_profile_and_never_a_guess() {
        // active slot 3 of 5
        let m = Arc::new(MockDevice::razer(0xA7, "n").answering(0x05, 0x84, &[3]));
        let d = naga_over(&m);
        assert_eq!(onboard_profile(&d).unwrap(), ButtonSlot::Onboard(3));
        assert_eq!(button_persist_slot(&d).unwrap(), ButtonSlot::Onboard(3));
        // a reply outside the declared slots (0, or 6 of 5) is refused, not clamped
        for bad in [0u8, 6] {
            let m = Arc::new(MockDevice::razer(0xA7, "n").answering(0x05, 0x84, &[bad]));
            let e = button_persist_slot(&naga_over(&m)).unwrap_err();
            assert_eq!(kind_of(&e), Some(ErrorKind::Unsupported), "{e:#}");
            assert!(format!("{e:#}").contains("refusing to guess"), "{e:#}");
        }
        // the getter failing is not a silent fallback to slot 1
        let m = Arc::new(MockDevice::razer(0xA7, "n").refusing(0x05, 0x84, 3));
        assert!(button_persist_slot(&naga_over(&m)).is_err());
        // no getter in the definition: the firmware's default slot 1
        let mut def = crate::registry::builtin_def("naga").unwrap();
        def.commands.remove("onboard_profile");
        let m = Arc::new(MockDevice::razer(0xA7, "n"));
        let d = Device::with_transport(def.clone(), 0xA7, Box::new(m.handle()));
        assert_eq!(button_persist_slot(&d).unwrap(), ButtonSlot::Onboard(1));
        assert!(m.asked().is_empty());
        assert_eq!(
            kind_of(&onboard_profile(&d).unwrap_err()),
            Some(ErrorKind::Unsupported)
        );
        // no onboard slots declared at all: Unsupported, nothing asked
        def.onboard_profiles = 0;
        let d = Device::with_transport(def, 0xA7, Box::new(m.handle()));
        let e = button_persist_slot(&d).unwrap_err();
        assert_eq!(kind_of(&e), Some(ErrorKind::Unsupported), "{e:#}");
        assert!(m.asked().is_empty());
    }

    #[test]
    fn button_reads_address_the_slot_asked_for() {
        let m = Arc::new(MockDevice::razer(0xA7, "n").answering(
            0x02,
            0x8C,
            &[2, 0x40, 0, 2, 2, 0, 0x04, 0, 0, 0],
        ));
        let d = naga_over(&m);
        assert_eq!(
            button_function(&d, ButtonSlot::Onboard(2), 0x40, false).unwrap(),
            ButtonRecord([2, 2, 0, 0x04, 0, 0, 0])
        );
        assert_eq!(&m.args_sent(2, 0x8C)[0][..3], &[2, 0x40, 0]);
        assert!(
            button_function(&d, ButtonSlot::Direct, 0x40, false).is_err(),
            "a reply echoing another slot is refused"
        );
    }
}
