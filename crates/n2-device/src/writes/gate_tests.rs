#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use super::*;
use crate::{PollPolicy, builtin_def};
use n2_data::kind_of;
use n2_testkit::MockDevice;
use std::sync::Arc;

fn naga_def() -> n2_data::DeviceDef {
    builtin_def("naga").unwrap()
}

fn over(def: n2_data::DeviceDef, pid: u16, m: &Arc<MockDevice>) -> Device {
    Device::with_transport(def, pid, Box::new(m.handle())).with_poll(PollPolicy::TEST)
}

/// The testkit's stateful Naga (every writable register a set/get pair from the ledger).
fn naga_mock() -> Arc<MockDevice> {
    n2_testkit::naga()
}

fn widow_mock() -> Arc<MockDevice> {
    Arc::new(
        MockDevice::razer(0x221, "Widow")
            .stateful((0x00, 0x04), (0x00, 0x84))
            .stateful((0x03, 0x03), (0x03, 0x83))
            .stateful((0x03, 0x0A), (0x03, 0x88))
            .answering(0x03, 0x0B, &[]),
    )
}

fn setters(m: &MockDevice) -> Vec<(u8, u8)> {
    m.asked()
        .into_iter()
        .filter(|&(_, id)| id & 0x80 == 0)
        .collect()
}

#[test]
fn pause_blocks_construction_and_every_later_write() {
    let _l = n2_testkit::lock();
    let _u = n2_testkit::on_drop(|| set_writes_paused(false));
    let m = naga_mock();
    let d = over(naga_def(), 0xA7, &m);
    let gate = WriteGate::new(&d).unwrap();
    set_writes_paused(true);
    assert!(writes_paused());
    assert_eq!(
        kind_of(&WriteGate::new(&d).err().unwrap()),
        Some(ErrorKind::Paused)
    );
    let e = gate.set_dpi(800, 800, Store::Volatile).unwrap_err();
    assert_eq!(kind_of(&e), Some(ErrorKind::Paused), "{e:#}");
    assert!(
        gate.set_polling_hz(1000).is_err() && gate.set_brightness(50, Store::Volatile).is_err()
    );
    assert!(
        gate.set_static_colour(Rgb::WHITE, Store::Volatile).is_err()
            && gate.release_custody().is_err()
    );
    assert!(
        m.asked().is_empty(),
        "a paused gate puts nothing on the wire"
    );
    set_writes_paused(false);
    gate.set_dpi(800, 800, Store::Volatile).unwrap();
}

#[test]
fn set_dpi_writes_volatile_and_verifies_the_same_plane() {
    let _l = n2_testkit::lock();
    let m = naga_mock();
    let d = over(naga_def(), 0xA7, &m);
    WriteGate::new(&d)
        .unwrap()
        .set_dpi(0x0320, 0x1F40, Store::Volatile)
        .unwrap();
    assert_eq!(
        &m.args_sent(4, 5)[0][..7],
        &[0, 0x03, 0x20, 0x1F, 0x40, 0, 0]
    );
    assert_eq!(setters(&m), vec![(4, 5)], "one write, volatile only");
    assert_eq!(
        m.args_sent(4, 0x85)[0][0],
        0,
        "read back from the volatile plane"
    );
    assert_eq!(read::dpi(&d).unwrap(), (800, 8000));
}

#[test]
fn persist_lands_volatile_first_then_the_onboard_plane_and_verifies_both() {
    let _l = n2_testkit::lock();
    let m = naga_mock();
    let d = over(naga_def(), 0xA7, &m);
    WriteGate::new(&d)
        .unwrap()
        .set_dpi(1600, 1600, Store::Persist)
        .unwrap();
    let sent = m.args_sent(4, 5);
    assert_eq!(
        (sent[0][0], sent[1][0]),
        (0, 1),
        "volatile plane first, then persist"
    );
    let reads = m.args_sent(4, 0x85);
    assert_eq!(
        (reads[0][0], reads[1][0]),
        (0, 1),
        "each plane verified on its own plane"
    );
    assert_eq!(read::dpi_in(&d, Store::Volatile).unwrap(), (1600, 1600));
    assert_eq!(read::dpi_in(&d, Store::Persist).unwrap(), (1600, 1600));
    // a later volatile write leaves the onboard plane alone
    WriteGate::new(&d)
        .unwrap()
        .set_dpi(800, 800, Store::Volatile)
        .unwrap();
    assert_eq!(read::dpi_in(&d, Store::Volatile).unwrap(), (800, 800));
    assert_eq!(read::dpi_in(&d, Store::Persist).unwrap(), (1600, 1600));
}

#[test]
fn a_write_the_device_does_not_hold_is_a_verify_failure() {
    let _l = n2_testkit::lock();
    let m = Arc::new(MockDevice::razer(0xA7, "x").answering(4, 5, &[]).answering(
        4,
        0x85,
        &[0, 0x01, 0x90, 0x01, 0x90],
    ));
    let d = over(naga_def(), 0xA7, &m);
    let e = WriteGate::new(&d)
        .unwrap()
        .set_dpi(800, 800, Store::Volatile)
        .unwrap_err();
    assert_eq!(kind_of(&e), Some(ErrorKind::VerifyFailed), "{e:#}");
    assert!(e.to_string().contains("400 x 400"), "{e}");
}

#[test]
fn a_refused_setter_is_reported_as_not_accepted() {
    let _l = n2_testkit::lock();
    let m = Arc::new(MockDevice::razer(0xA7, "x").refusing(4, 5, 3));
    let d = over(naga_def(), 0xA7, &m);
    let e = WriteGate::new(&d)
        .unwrap()
        .set_dpi(800, 800, Store::Volatile)
        .unwrap_err();
    assert!(format!("{e:#}").contains("was not accepted"), "{e:#}");
    assert!(format!("{e:#}").contains("FAIL"), "{e:#}");
}

#[test]
fn out_of_range_inputs_never_reach_the_wire() {
    let _l = n2_testkit::lock();
    let m = naga_mock();
    let d = over(naga_def(), 0xA7, &m);
    let g = WriteGate::new(&d).unwrap();
    assert!(g.set_dpi(50, 800, Store::Volatile).is_err());
    assert!(g.set_dpi_stages(&[], 0, Store::Volatile).is_err());
    assert!(
        g.set_dpi_stages(&[DpiStage::symmetric(50_000)], 0, Store::Volatile)
            .is_err()
    );
    assert!(g.set_brightness(101, Store::Volatile).is_err());
    assert!(g.set_polling_hz(750).is_err());
    assert!(g.set_polling_hz(0).is_err());
    assert!(g.set_device_mode(2).is_err());
    assert!(m.asked().is_empty());
}

#[test]
fn a_device_without_the_capability_is_refused_before_the_wire() {
    let _l = n2_testkit::lock();
    let m = widow_mock();
    let d = over(builtin_def("blackwidow").unwrap(), 0x221, &m);
    let g = WriteGate::new(&d).unwrap();
    assert_eq!(
        kind_of(&g.set_dpi(800, 800, Store::Volatile).unwrap_err()),
        Some(ErrorKind::Unsupported)
    );
    assert!(
        g.set_dpi_stages(&[DpiStage::symmetric(800)], 0, Store::Volatile)
            .is_err()
    );
    assert!(g.set_polling_hz(1000).is_err());
    assert!(
        g.write_button(
            0x40,
            ButtonRecord([2, 1, 0, 0x1E, 0, 0, 0]),
            ButtonSlot::Direct
        )
        .is_err()
    );
    assert!(g.button_slots(Store::Persist).is_err());
    assert!(m.asked().is_empty());
}

#[test]
fn a_definition_cannot_redirect_a_setter_to_another_opcode() {
    let _l = n2_testkit::lock();
    let m = naga_mock();
    let mut def = naga_def();
    // "set_dpi" pointed at 0x04/0x07: the capability exists, but the opcode is not the protocol's.
    def.commands.get_mut("set_dpi").unwrap().id = 0x07;
    let d = over(def, 0xA7, &m);
    let e = WriteGate::new(&d)
        .unwrap()
        .set_dpi(800, 800, Store::Volatile)
        .unwrap_err();
    assert!(e.to_string().contains("not the protocol's"), "{e}");
    assert!(m.asked().is_empty());
    // And the device layer would refuse an unknown setter even if the gate asked.
    assert!(!d.knows_setter(0x04, 0x07));
}

#[test]
fn stage_writes_verify_the_whole_table_on_each_plane() {
    let _l = n2_testkit::lock();
    let m = naga_mock();
    let d = over(naga_def(), 0xA7, &m);
    let stages = [
        DpiStage::symmetric(800),
        DpiStage {
            x: 30_000,
            y: 6_400,
        },
    ];
    WriteGate::new(&d)
        .unwrap()
        .set_dpi_stages(&stages, 1, Store::Persist)
        .unwrap();
    let sent = m.args_sent(4, 6);
    assert_eq!(sent.len(), 2);
    assert_eq!(
        &sent[0][..3],
        &[0, 2, 2],
        "volatile, active stage 2 (1-based), two stages"
    );
    assert_eq!(sent[1][0], 1);
    assert_eq!(&sent[0][10..17], &[2, 0x75, 0x30, 0x19, 0x00, 0, 0]);
    let table = read::dpi_stages(&d, Store::Persist).unwrap();
    assert_eq!(table.stages, stages.to_vec());
    assert_eq!(table.active, Some(1));
    // an out-of-range active index clamps to the last stage instead of failing
    WriteGate::new(&d)
        .unwrap()
        .set_dpi_stages(&stages, 9, Store::Volatile)
        .unwrap();
    assert_eq!(
        read::dpi_stages(&d, Store::Volatile).unwrap().active,
        Some(1)
    );
}

#[test]
fn a_stage_table_the_device_mangles_is_not_trusted() {
    let _l = n2_testkit::lock();
    let mut echo = vec![0u8, 1, 1, 1, 0x03, 0x20, 0x03, 0x20, 0, 0]; // one 800 stage, active 1
    echo.resize(38, 0);
    let m = Arc::new(
        MockDevice::razer(0xA7, "x")
            .answering(4, 6, &[])
            .answering(4, 0x86, &echo),
    );
    let d = over(naga_def(), 0xA7, &m);
    let e = WriteGate::new(&d)
        .unwrap()
        .set_dpi_stages(
            &[DpiStage::symmetric(800), DpiStage::symmetric(1600)],
            0,
            Store::Volatile,
        )
        .unwrap_err();
    assert_eq!(kind_of(&e), Some(ErrorKind::VerifyFailed), "{e:#}");
}

#[test]
fn stage_writes_need_a_readback_getter() {
    let _l = n2_testkit::lock();
    let m = naga_mock();
    let mut def = naga_def();
    def.commands.remove("dpi_stages_active");
    let d = over(def, 0xA7, &m);
    let e = WriteGate::new(&d)
        .unwrap()
        .set_dpi_stages(&[DpiStage::symmetric(800)], 0, Store::Volatile)
        .unwrap_err();
    assert!(format!("{e:#}").contains("unverifiable"), "{e:#}");
    assert!(m.asked().is_empty());
}

#[test]
fn polling_uses_the_legacy_divisor_up_to_1000_and_hires_above() {
    let _l = n2_testkit::lock();
    let m = Arc::new(
        MockDevice::razer(0xA7, "x")
            .stateful((0x00, 0x05), (0x00, 0x85))
            .answering(0x00, 0x40, &[])
            .answering(0x00, 0xC0, &[0x04]),
    );
    let d = over(naga_def(), 0xA7, &m);
    let g = WriteGate::new(&d).unwrap();
    assert_eq!(g.set_polling_hz(500).unwrap(), 500);
    assert_eq!(m.args_sent(0, 5)[0][0], 2);
    assert_eq!(read::polling_hz(&d).unwrap(), 500);
    assert_eq!(g.set_polling_hz(2000).unwrap(), 2000);
    assert_eq!(&m.args_sent(0, 0x40)[0][..2], &[0x00, 0x04]);
    assert_eq!(
        kind_of(&g.set_polling_hz(3000).unwrap_err()),
        Some(ErrorKind::BadInput(Subject::PollingRate))
    );
    // the device reports another rate than written
    let e = g.set_polling_hz(8000).unwrap_err();
    assert_eq!(kind_of(&e), Some(ErrorKind::VerifyFailed), "{e:#}");
}

#[test]
fn hires_polling_requires_hires_hardware() {
    let _l = n2_testkit::lock();
    let m = Arc::new(MockDevice::razer(0xA7, "x").stateful((0x00, 0x05), (0x00, 0x85)));
    let mut def = naga_def();
    def.commands.remove("set_polling2");
    let d = over(def, 0xA7, &m);
    let g = WriteGate::new(&d).unwrap();
    assert_eq!(
        kind_of(&g.set_polling_hz(4000).unwrap_err()),
        Some(ErrorKind::Unsupported)
    );
    assert!(g.set_polling_hz(1000).is_ok());
    let w = widow_mock();
    let wd = over(builtin_def("blackwidow").unwrap(), 0x221, &w);
    assert!(WriteGate::new(&wd).unwrap().set_polling_hz(1000).is_err());
}

#[test]
fn matrix_brightness_verifies_the_exact_region_and_level() {
    let _l = n2_testkit::lock();
    let m = naga_mock();
    let d = over(naga_def(), 0xA7, &m);
    WriteGate::new(&d)
        .unwrap()
        .set_brightness(50, Store::Persist)
        .unwrap();
    let sent = m.args_sent(0x0F, 4);
    assert_eq!(sent.len(), 2);
    assert_eq!(&sent[0][..3], &[0, 4, 127]);
    assert_eq!(&sent[1][..3], &[1, 4, 127]);
    assert_eq!(read::brightness_percent(&d).unwrap(), 50);
    let lying = Arc::new(
        MockDevice::razer(0xA7, "x")
            .answering(0x0F, 4, &[])
            .answering(0x0F, 0x84, &[0, 4, 9]),
    );
    let d = over(naga_def(), 0xA7, &lying);
    let e = WriteGate::new(&d)
        .unwrap()
        .set_brightness(100, Store::Volatile)
        .unwrap_err();
    assert_eq!(kind_of(&e), Some(ErrorKind::VerifyFailed), "{e:#}");
}

#[test]
fn legacy_brightness_goes_through_the_lighting_block_with_its_own_prefix() {
    let _l = n2_testkit::lock();
    let m = widow_mock();
    let d = over(builtin_def("blackwidow").unwrap(), 0x221, &m);
    WriteGate::new(&d)
        .unwrap()
        .set_brightness(100, Store::Volatile)
        .unwrap();
    assert_eq!(
        &m.args_sent(3, 3)[0][..3],
        &[0x01, 0x05, 255],
        "the def's own varstore + region prefix"
    );
    assert_eq!(
        m.log().iter().find(|b| (b[7], b[8]) == (3, 3)).unwrap()[2],
        0xFF,
        "device-default tx"
    );
    // driver custody was taken first, verified
    assert_eq!(m.args_sent(0, 4)[0][0], 3);
}

#[test]
fn button_writes_go_to_the_direct_profile_and_are_verified() {
    let _l = n2_testkit::lock();
    let m = naga_mock();
    let d = over(naga_def(), 0xA7, &m);
    let g = WriteGate::new(&d).unwrap();
    let rec = ButtonRecord([2, 2, 0x02, 0x1B, 0, 0, 0]);
    g.write_button(0x4B, rec, ButtonSlot::Direct).unwrap();
    assert_eq!(
        &m.args_sent(2, 0x0C)[0][..10],
        &[0, 0x4B, 0, 2, 2, 0x02, 0x1B, 0, 0, 0]
    );
    assert_eq!(
        read::button_function(&d, ButtonSlot::Direct, 0x4B, false).unwrap(),
        rec
    );
    // not a button this def lists
    let e = g.write_button(0x10, rec, ButtonSlot::Direct).unwrap_err();
    assert!(
        e.to_string()
            .contains("lists no firmware-assignable button"),
        "{e}"
    );
    // a record whose length byte overruns its data
    assert!(
        g.write_button(
            0x4B,
            ButtonRecord([2, 9, 0, 0, 0, 0, 0]),
            ButtonSlot::Direct
        )
        .is_err()
    );
    assert_eq!(
        m.args_sent(2, 0x0C).len(),
        1,
        "only the good write reached the device"
    );
}

#[test]
fn a_button_the_device_does_not_hold_fails_verification() {
    let _l = n2_testkit::lock();
    let m = Arc::new(
        MockDevice::razer(0xA7, "x")
            .answering(2, 0x0C, &[])
            .answering(2, 0x8C, &[0, 0x4B, 0, 2, 1, 0, 0x2E, 0, 0, 0]),
    );
    let d = over(naga_def(), 0xA7, &m);
    let e = WriteGate::new(&d)
        .unwrap()
        .write_button(
            0x4B,
            ButtonRecord([2, 2, 0, 0x1B, 0, 0, 0]),
            ButtonSlot::Direct,
        )
        .unwrap_err();
    assert_eq!(kind_of(&e), Some(ErrorKind::VerifyFailed), "{e:#}");
}

#[test]
fn a_button_write_lands_in_the_onboard_slot_it_names_and_is_verified_there() {
    let _l = n2_testkit::lock();
    let m = naga_mock();
    let d = over(naga_def(), 0xA7, &m);
    let g = WriteGate::new(&d).unwrap();
    let rec = ButtonRecord([2, 2, 0x01, 0x16, 0, 0, 0]);
    g.write_button(0x40, rec, ButtonSlot::Onboard(3)).unwrap();
    assert_eq!(
        &m.args_sent(2, 0x0C)[0][..10],
        &[3, 0x40, 0, 2, 2, 0x01, 0x16, 0, 0, 0],
        "the profile byte addresses slot 3"
    );
    assert_eq!(
        &m.args_sent(2, 0x8C)[0][..3],
        &[3, 0x40, 0],
        "verified on the same slot"
    );
    assert_eq!(setters(&m), vec![(2, 0x0C)], "no commit or switch step");
    assert_eq!(
        read::button_function(&d, ButtonSlot::Onboard(3), 0x40, false).unwrap(),
        rec
    );
    // the planes are independent: the direct profile and the other slots never saw it
    for other in [ButtonSlot::Direct, ButtonSlot::Onboard(1)] {
        assert!(
            read::button_function(&d, other, 0x40, false).is_err(),
            "{other} is untouched"
        );
    }
    let live = ButtonRecord([2, 2, 0, 0x04, 0, 0, 0]);
    g.write_button(0x40, live, ButtonSlot::Direct).unwrap();
    assert_eq!(
        read::button_function(&d, ButtonSlot::Onboard(3), 0x40, false).unwrap(),
        rec,
        "a live write leaves the onboard slot alone"
    );
}

#[test]
fn slots_the_device_does_not_declare_are_refused_before_the_wire() {
    let _l = n2_testkit::lock();
    let m = naga_mock();
    let rec = ButtonRecord([2, 2, 0, 0x04, 0, 0, 0]);
    let d = over(naga_def(), 0xA7, &m);
    let g = WriteGate::new(&d).unwrap();
    for bad in [ButtonSlot::Onboard(0), ButtonSlot::Onboard(6)] {
        let e = g.write_button(0x40, rec, bad).unwrap_err();
        assert_eq!(
            kind_of(&e),
            Some(ErrorKind::BadInput(Subject::Button)),
            "{e:#}"
        );
    }
    let mut three = naga_def();
    three.onboard_profiles = 3;
    let d3 = over(three, 0xA7, &m);
    let e = WriteGate::new(&d3)
        .unwrap()
        .write_button(0x40, rec, ButtonSlot::Onboard(4))
        .unwrap_err();
    assert!(e.to_string().contains("slots 1..=3"), "{e}");
    let mut none = naga_def();
    none.onboard_profiles = 0;
    let d0 = over(none, 0xA7, &m);
    let g0 = WriteGate::new(&d0).unwrap();
    assert!(g0.write_button(0x40, rec, ButtonSlot::Onboard(1)).is_err());
    assert_eq!(
        kind_of(&g0.button_slots(Store::Persist).unwrap_err()),
        Some(ErrorKind::Unsupported),
        "persist has no target on a device without onboard slots"
    );
    assert_eq!(
        g0.button_slots(Store::Volatile).unwrap(),
        vec![ButtonSlot::Direct]
    );
    assert!(m.asked().is_empty(), "nothing reached the wire");
}

#[test]
fn persisted_buttons_target_the_live_profile_then_the_active_onboard_slot() {
    let _l = n2_testkit::lock();
    let m = Arc::new(n2_testkit::naga_phantom().answering(0x05, 0x84, &[2]));
    let d = over(naga_def(), 0xA7, &m);
    let g = WriteGate::new(&d).unwrap();
    assert_eq!(
        g.button_slots(Store::Persist).unwrap(),
        vec![ButtonSlot::Direct, ButtonSlot::Onboard(2)]
    );
    assert_eq!(
        g.button_slots(Store::Volatile).unwrap(),
        vec![ButtonSlot::Direct]
    );
    assert!(setters(&m).is_empty(), "resolving the slots writes nothing");
}

#[test]
fn an_onboard_record_the_device_does_not_hold_fails_verification() {
    let _l = n2_testkit::lock();
    // accepted, but the slot-1 getter keeps reporting the factory record
    let m = Arc::new(
        MockDevice::razer(0xA7, "x")
            .answering(2, 0x0C, &[])
            .answering(2, 0x8C, &[1, 0x4B, 0, 2, 1, 0, 0x2E, 0, 0, 0]),
    );
    let d = over(naga_def(), 0xA7, &m);
    let e = WriteGate::new(&d)
        .unwrap()
        .write_button(
            0x4B,
            ButtonRecord([2, 2, 0, 0x1B, 0, 0, 0]),
            ButtonSlot::Onboard(1),
        )
        .unwrap_err();
    assert_eq!(kind_of(&e), Some(ErrorKind::VerifyFailed), "{e:#}");
    assert!(e.to_string().contains("onboard slot 1"), "{e}");
}

#[test]
fn a_paused_gate_writes_no_button_to_any_slot() {
    let _l = n2_testkit::lock();
    let _u = n2_testkit::on_drop(|| set_writes_paused(false));
    let m = naga_mock();
    let d = over(naga_def(), 0xA7, &m);
    let g = WriteGate::new(&d).unwrap();
    set_writes_paused(true);
    let rec = ButtonRecord([2, 2, 0, 0x04, 0, 0, 0]);
    for slot in [ButtonSlot::Direct, ButtonSlot::Onboard(1)] {
        assert_eq!(
            kind_of(&g.write_button(0x40, rec, slot).unwrap_err()),
            Some(ErrorKind::Paused)
        );
    }
    assert_eq!(
        kind_of(&g.button_slots(Store::Persist).unwrap_err()),
        Some(ErrorKind::Paused)
    );
    assert!(m.asked().is_empty(), "not even the active-slot read");
}

#[test]
fn static_colour_matrix_volatile_then_persist() {
    let _l = n2_testkit::lock();
    let m = naga_mock();
    let d = over(naga_def(), 0xA7, &m);
    WriteGate::new(&d)
        .unwrap()
        .set_static_colour(Rgb::new(255, 0, 128), Store::Persist)
        .unwrap();
    let sent = m.args_sent(0x0F, 2);
    assert_eq!(&sent[0][..9], &[0, 4, 1, 0, 0, 1, 255, 0, 128]);
    assert_eq!(sent[1][0], 1, "persist plane second");
    let log = m.log();
    let write = log.iter().find(|b| (b[7], b[8]) == (0x0F, 2)).unwrap();
    assert_eq!(write[6], 9, "matrix data_size follows the arg count");
}

#[test]
fn static_colour_legacy_takes_driver_custody_and_refuses_persist() {
    let _l = n2_testkit::lock();
    let m = widow_mock();
    let d = over(builtin_def("blackwidow").unwrap(), 0x221, &m);
    let g = WriteGate::new(&d).unwrap();
    let e = g.set_static_colour(Rgb::WHITE, Store::Persist).unwrap_err();
    assert_eq!(kind_of(&e), Some(ErrorKind::Unsupported), "{e:#}");
    assert!(m.asked().is_empty());
    g.set_static_colour(Rgb::new(1, 2, 3), Store::Volatile)
        .unwrap();
    g.set_static_colour(Rgb::new(4, 5, 6), Store::Volatile)
        .unwrap();
    assert_eq!(&m.args_sent(3, 0x0A)[0][..4], &[0x06, 1, 2, 3]);
    let log = m.log();
    let write = log.iter().find(|b| (b[7], b[8]) == (3, 0x0A)).unwrap();
    assert_eq!(
        (write[2], write[6]),
        (0x3F, 4),
        "lighting tx override and fixed data size"
    );
    assert_eq!(
        m.args_sent(0, 4).len(),
        1,
        "custody was taken once for two writes"
    );
}

#[test]
fn a_lighting_write_that_does_not_land_is_not_trusted() {
    let _l = n2_testkit::lock();
    let m = Arc::new(
        MockDevice::razer(0xA7, "x")
            .answering(0x0F, 2, &[])
            .answering(0x0F, 0x82, &[0, 4, 0]),
    );
    let d = over(naga_def(), 0xA7, &m);
    let e = WriteGate::new(&d)
        .unwrap()
        .set_static_colour(Rgb::WHITE, Store::Volatile)
        .unwrap_err();
    assert_eq!(kind_of(&e), Some(ErrorKind::VerifyFailed), "{e:#}");
    // legacy coarse check: an all-zero state means nothing lit
    let w = Arc::new(
        MockDevice::razer(0x221, "w")
            .answering(0, 0x84, &[3, 0])
            .answering(3, 0x0A, &[])
            .answering(3, 0x88, &[0; 6]),
    );
    let wd = over(builtin_def("blackwidow").unwrap(), 0x221, &w);
    assert!(
        WriteGate::new(&wd)
            .unwrap()
            .set_static_colour(Rgb::WHITE, Store::Volatile)
            .is_err()
    );
}

#[test]
fn lighting_verification_follows_the_declared_protocol_not_the_getter_class() {
    let _l = n2_testkit::lock();
    // A matrix def whose lighting_state getter is not class 0x0F: the exact effect-byte check
    // still applies, so a state that is merely non-zero is not taken as success.
    let mut def = naga_def();
    let state = def.commands.get_mut("lighting_state").unwrap();
    (state.class, state.id) = (0x03, 0x88);
    let m = Arc::new(
        MockDevice::razer(0xA7, "x")
            .answering(0x0F, 2, &[])
            .answering(0x03, 0x88, &[0, 4, 0x07, 9, 9]),
    );
    let d = over(def, 0xA7, &m);
    let e = WriteGate::new(&d)
        .unwrap()
        .set_static_colour(Rgb::WHITE, Store::Volatile)
        .unwrap_err();
    assert_eq!(kind_of(&e), Some(ErrorKind::VerifyFailed), "{e:#}");
}

#[test]
fn lighting_writes_need_a_verifier_before_they_are_made() {
    let _l = n2_testkit::lock();
    let m = naga_mock();
    let mut def = naga_def();
    def.commands.remove("lighting_state");
    let d = over(def, 0xA7, &m);
    let g = WriteGate::new(&d).unwrap();
    assert!(g.set_static_colour(Rgb::WHITE, Store::Volatile).is_err());
    assert!(g.write_frame(&[Rgb::WHITE, Rgb::WHITE]).is_err());
    assert!(m.asked().is_empty());
    let mut no_static = naga_def();
    no_static
        .lighting
        .as_mut()
        .unwrap()
        .effects
        .remove("static");
    let d = over(no_static, 0xA7, &m);
    assert_eq!(
        kind_of(
            &WriteGate::new(&d)
                .unwrap()
                .set_static_colour(Rgb::WHITE, Store::Volatile)
                .unwrap_err()
        ),
        Some(ErrorKind::Unsupported)
    );
}

#[test]
fn frames_paint_rows_display_and_verify_the_custom_effect() {
    let _l = n2_testkit::lock();
    let m = naga_mock();
    let d = over(naga_def(), 0xA7, &m);
    let g = WriteGate::new(&d).unwrap();
    g.write_frame(&[Rgb::new(1, 2, 3), Rgb::new(4, 5, 6)])
        .unwrap();
    assert_eq!(
        &m.args_sent(0x0F, 3)[0][..11],
        &[0, 4, 0, 0, 1, 1, 2, 3, 4, 5, 6]
    );
    assert_eq!(
        &m.args_sent(0x0F, 2)[0][..3],
        &[0, 4, 8],
        "display with the extended-matrix custom id"
    );
    assert!(
        g.write_frame(&[Rgb::WHITE])
            .unwrap_err()
            .to_string()
            .contains("has 2 LEDs")
    );

    let w = widow_mock();
    let wd = over(builtin_def("blackwidow").unwrap(), 0x221, &w);
    WriteGate::new(&wd)
        .unwrap()
        .write_frame(&vec![Rgb::new(9, 9, 9); 132])
        .unwrap();
    assert_eq!(w.args_sent(3, 0x0B).len(), 6);
    assert_eq!(&w.args_sent(3, 0x0A)[0][..2], &[0x05, 0x00]);
}

#[test]
fn custody_returns_a_firmware_device_from_driver_mode_and_can_be_released() {
    let _l = n2_testkit::lock();
    let m = Arc::new(
        MockDevice::razer(0xA7, "x")
            .answering(0, 0x84, &[3, 0])
            .stateful((0, 4), (0, 0x84))
            .stateful((4, 5), (4, 0x85)),
    );
    let d = over(naga_def(), 0xA7, &m);
    let g = WriteGate::new(&d).unwrap();
    g.set_dpi(800, 800, Store::Volatile).unwrap();
    assert_eq!(
        m.args_sent(0, 4)[0][0],
        0,
        "a firmware-custody device is returned to normal mode"
    );
    g.release_custody().unwrap();
    assert_eq!(m.args_sent(0, 4).len(), 2);
    g.set_device_mode(3).unwrap();
    assert_eq!(read::device_mode(&d).unwrap(), 3);
}

#[test]
fn a_gate_that_took_driver_custody_releases_it_on_drop() {
    let _l = n2_testkit::lock();
    let m = widow_mock();
    let d = over(builtin_def("blackwidow").unwrap(), 0x221, &m);
    {
        let g = WriteGate::new(&d).unwrap();
        g.set_static_colour(Rgb::new(1, 2, 3), Store::Volatile)
            .unwrap();
        assert_eq!(read::device_mode(&d).unwrap(), ledger::MODE_DRIVER);
    }
    let modes: Vec<u8> = m.args_sent(0, 4).iter().map(|a| a[0]).collect();
    assert_eq!(
        modes,
        vec![3, 0],
        "driver for the write, firmware again after"
    );
    assert_eq!(read::device_mode(&d).unwrap(), ledger::MODE_NORMAL);

    // Already in driver mode before the gate: nothing to undo.
    {
        let g = WriteGate::new(&d).unwrap();
        g.set_device_mode(ledger::MODE_DRIVER).unwrap();
    }
    {
        let g = WriteGate::new(&d).unwrap();
        g.set_static_colour(Rgb::WHITE, Store::Volatile).unwrap();
    }
    assert_eq!(read::device_mode(&d).unwrap(), ledger::MODE_DRIVER);

    // A gate that never wrote, or a firmware-custody device, sends no release.
    let n = m.args_sent(0, 4).len();
    drop(WriteGate::new(&d).unwrap());
    assert_eq!(m.args_sent(0, 4).len(), n);
}

#[test]
fn a_mode_switch_the_device_does_not_hold_aborts_the_write() {
    let _l = n2_testkit::lock();
    // the getter keeps saying driver mode, whatever is written
    let m = Arc::new(
        MockDevice::razer(0xA7, "x")
            .answering(0, 0x84, &[3, 0])
            .answering(0, 4, &[])
            .answering(4, 5, &[]),
    );
    let d = over(naga_def(), 0xA7, &m);
    let e = WriteGate::new(&d)
        .unwrap()
        .set_dpi(800, 800, Store::Volatile)
        .unwrap_err();
    assert_eq!(kind_of(&e), Some(ErrorKind::VerifyFailed), "{e:#}");
    assert!(m.args_sent(4, 5).is_empty(), "no write without custody");
}
