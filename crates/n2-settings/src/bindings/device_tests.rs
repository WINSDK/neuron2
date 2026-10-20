//! Bindings against a mock Naga whose `02/0C` -> `02/8C` registers are kept per
//! `[profile, button, shift]`, like the firmware, so multi-button writes and captures are real.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use crate::bindings::record::{encode, read_record, stock};
use crate::bindings::{BindingSet, Button, DpiStep, MouseButton, Output};
use n2_data::{ButtonSlot, ErrorKind, Store, kind_of};
use n2_device::{Device, PollPolicy, builtin_def};
use n2_device::{WriteGate, set_writes_paused};
use n2_testkit::{Fault, MockDevice};
use std::sync::Arc;

/// Every listed button starts on its factory record in the direct profile and in the active
/// onboard slot (the phantom reports slot [`n2_testkit::NAGA_ACTIVE_SLOT`]).
fn mock() -> Arc<MockDevice> {
    let mut m = n2_testkit::naga_phantom();
    for b in builtin_def("naga").unwrap().buttons {
        for slot in [0, n2_testkit::NAGA_ACTIVE_SLOT] {
            m = m.seeding((0x02, 0x8C), &[slot, b.id, 0, 2, 1, 0, b.stock_usage]);
        }
    }
    Arc::new(m)
}

const ONBOARD: ButtonSlot = ButtonSlot::Onboard(n2_testkit::NAGA_ACTIVE_SLOT);

/// The curated Naga (all of its listed buttons) over the mock.
fn naga(m: &Arc<MockDevice>) -> Device {
    Device::with_transport(builtin_def("naga").unwrap(), 0xA7, Box::new(m.handle()))
        .with_poll(PollPolicy::TEST)
}

fn set_of(pairs: &[(u8, &str)]) -> BindingSet {
    let mut s = BindingSet::new();
    for (b, o) in pairs {
        s.bind(Button(*b), o.parse().unwrap());
    }
    s
}

#[test]
fn apply_writes_and_verifies_each_bind() {
    let _l = n2_testkit::lock();
    let m = mock();
    let d = naga(&m);
    let set = set_of(&[(0x40, "ctrl+shift+s"), (0x41, "f13")]);
    let out = set
        .apply(&WriteGate::new(&d).unwrap(), Store::Volatile, false)
        .unwrap();
    assert!(out.is_clean(), "{out:?}");
    assert_eq!(out.written, vec![Button(0x40), Button(0x41)]);
    let sent = m.args_sent(2, 0x0C);
    assert_eq!(sent.len(), 2);
    assert_eq!(&sent[0][..10], &[0, 0x40, 0, 2, 2, 3, 0x16, 0, 0, 0]);
    assert_eq!(&sent[1][..10], &[0, 0x41, 0, 2, 2, 0, 0x68, 0, 0, 0]);
    assert_eq!(
        read_record(&d, ButtonSlot::Direct, Button(0x40)).unwrap(),
        encode("ctrl+shift+s".parse().unwrap())
    );
    assert_eq!(
        read_record(&d, ButtonSlot::Direct, Button(0x41)).unwrap(),
        encode("f13".parse().unwrap())
    );
    assert_eq!(
        read_record(&d, ButtonSlot::Direct, Button(0x42)).unwrap(),
        stock(0x20),
        "an unbound neighbour is untouched"
    );
    assert_eq!(out.slots, vec![ButtonSlot::Direct]);
    assert_eq!(
        read_record(&d, ONBOARD, Button(0x40)).unwrap(),
        stock(0x1E),
        "a volatile apply leaves the onboard slot alone"
    );
}

#[test]
fn persist_writes_the_live_profile_then_the_active_onboard_slot() {
    let _l = n2_testkit::lock();
    let m = mock();
    let d = naga(&m);
    let set = set_of(&[(0x40, "ctrl+shift+s")]);
    let out = set
        .apply(&WriteGate::new(&d).unwrap(), Store::Persist, false)
        .unwrap();
    assert!(out.is_clean(), "{out:?}");
    assert_eq!(out.slots, vec![ButtonSlot::Direct, ONBOARD]);
    assert_eq!(out.onboard(), Some(ONBOARD));
    let sent = m.args_sent(2, 0x0C);
    assert_eq!(
        sent.iter().map(|a| a[0]).collect::<Vec<_>>(),
        vec![0, n2_testkit::NAGA_ACTIVE_SLOT],
        "live first, then the onboard slot"
    );
    let want = encode("ctrl+shift+s".parse().unwrap());
    for slot in [ButtonSlot::Direct, ONBOARD] {
        assert_eq!(read_record(&d, slot, Button(0x40)).unwrap(), want, "{slot}");
    }
    // a later live-only write does not touch the stored slot
    set_of(&[(0x40, "a")])
        .apply(&WriteGate::new(&d).unwrap(), Store::Volatile, false)
        .unwrap();
    assert_eq!(read_record(&d, ONBOARD, Button(0x40)).unwrap(), want);
    // and capture on the onboard slot reads the persisted bind back
    let (got, _) = BindingSet::capture(&d, ONBOARD).unwrap();
    assert_eq!(got.get(Button(0x40)), set.get(Button(0x40)));
}

#[test]
fn persist_on_a_device_without_onboard_slots_writes_nothing() {
    let _l = n2_testkit::lock();
    let m = mock();
    let mut def = builtin_def("naga").unwrap();
    def.onboard_profiles = 0;
    let d = Device::with_transport(def, 0xA7, Box::new(m.handle())).with_poll(PollPolicy::TEST);
    let gate = WriteGate::new(&d).unwrap();
    let e = set_of(&[(0x40, "a")])
        .apply(&gate, Store::Persist, false)
        .unwrap_err();
    assert_eq!(kind_of(&e), Some(ErrorKind::Unsupported), "{e:#}");
    assert!(
        BindingSet::restore_stock(&gate, Store::Persist).is_err(),
        "nor a persisted factory reset"
    );
    assert!(m.args_sent(2, 0x0C).is_empty());
}

#[test]
fn an_onboard_verify_failure_is_a_failed_entry_naming_the_slot() {
    let _l = n2_testkit::lock();
    let m = mock();
    // Conversations of a persisted one-button apply: the active-slot read, custody's mode read,
    // the live write and its read-back, the onboard write, then the onboard read-back - which
    // comes back holding the factory record instead of the bind.
    for _ in 0..5 {
        m.inject(Fault::Pass);
    }
    m.inject(Fault::Garbage(vec![
        n2_testkit::NAGA_ACTIVE_SLOT,
        0x40,
        0,
        2,
        1,
        0,
        0x1E,
    ]));
    let d = naga(&m);
    let out = set_of(&[(0x40, "b")])
        .apply(&WriteGate::new(&d).unwrap(), Store::Persist, false)
        .unwrap();
    assert!(out.written.is_empty(), "{out:?}");
    let e = &out.failed[0].1;
    assert_eq!(kind_of(e), Some(ErrorKind::VerifyFailed), "{e:#}");
    assert!(format!("{e:#}").contains("onboard slot 1"), "{e:#}");
    assert_eq!(
        read_record(&d, ButtonSlot::Direct, Button(0x40)).unwrap(),
        encode("b".parse().unwrap()),
        "the live write had landed: reported as failed, not rolled back"
    );
}

#[test]
fn a_failed_live_write_never_reaches_the_onboard_slot() {
    let _l = n2_testkit::lock();
    // Every read-back echoes slot 1, so the live (slot 0) verify fails first.
    let m = Arc::new(
        MockDevice::razer(0xA7, "y")
            .stateful((0x00, 0x04), (0x00, 0x84))
            .answering(0x05, 0x84, &[1])
            .answering(0x02, 0x0C, &[])
            .answering(0x02, 0x8C, &[1, 0x40, 0, 2, 1, 0, 0x1E]),
    );
    let d = naga(&m);
    let out = set_of(&[(0x40, "b")])
        .apply(&WriteGate::new(&d).unwrap(), Store::Persist, false)
        .unwrap();
    assert_eq!(out.failed.len(), 1, "{out:?}");
    assert!(
        format!("{:#}", out.failed[0].1).contains("live profile"),
        "{:#}",
        out.failed[0].1
    );
    assert_eq!(
        m.args_sent(2, 0x0C).len(),
        1,
        "the onboard slot was not written"
    );
}

#[test]
fn invalid_set_writes_nothing() {
    let _l = n2_testkit::lock();
    let m = mock();
    let d = naga(&m);
    let set = set_of(&[(0x40, "a"), (0x10, "b")]);
    let e = set
        .apply(&WriteGate::new(&d).unwrap(), Store::Volatile, false)
        .unwrap_err();
    assert!(e.to_string().contains("button 16"), "{e}");
    assert!(m.args_sent(2, 0x0C).is_empty());
}

#[test]
fn unverified_outputs_are_refused_unless_allowed() {
    let _l = n2_testkit::lock();
    let m = mock();
    let d = naga(&m);
    let mut set = BindingSet::new();
    set.bind(
        Button(0x40),
        Output::Mouse {
            button: MouseButton::Back,
        },
    );
    set.bind(
        Button(0x41),
        Output::Dpi {
            step: DpiStep::Cycle,
        },
    );
    let gate = WriteGate::new(&d).unwrap();
    let e = set.apply(&gate, Store::Volatile, false).unwrap_err();
    assert_eq!(kind_of(&e), Some(ErrorKind::Unverified), "{e:#}");
    assert!(m.args_sent(2, 0x0C).is_empty());
    assert!(set.apply(&gate, Store::Volatile, true).unwrap().is_clean());
    assert_eq!(m.args_sent(2, 0x0C).len(), 2);
}

#[test]
fn a_verify_failure_is_a_failed_entry_and_the_rest_continue() {
    let _l = n2_testkit::lock();
    // The getter never changes: every write fails read-back.
    let m = Arc::new(
        MockDevice::razer(0xA7, "x")
            .stateful((0x00, 0x04), (0x00, 0x84))
            .answering(0x02, 0x0C, &[])
            .answering(0x02, 0x8C, &[0, 0x40, 0, 2, 1, 0, 0x1E]),
    );
    let d = naga(&m);
    let out = set_of(&[(0x40, "b"), (0x41, "c")])
        .apply(&WriteGate::new(&d).unwrap(), Store::Volatile, false)
        .unwrap();
    assert!(out.written.is_empty());
    assert_eq!(out.failed.len(), 2, "{out:?}");
    assert!(
        n2_data::kind_of(&out.failed[0].1) == Some(n2_data::ErrorKind::VerifyFailed),
        "{:?}",
        out.failed
    );
}

#[test]
fn paused_writes_fail_the_gate_before_any_bind() {
    let _l = n2_testkit::lock();
    let _u = n2_testkit::on_drop(|| set_writes_paused(false));
    let m = mock();
    let d = naga(&m);
    set_writes_paused(true);
    assert!(WriteGate::new(&d).is_err());
    assert!(m.args_sent(2, 0x0C).is_empty());
}

#[test]
fn restore_stock_writes_every_listed_button_factory_record() {
    let _l = n2_testkit::lock();
    let m = mock();
    let d = naga(&m);
    let out = BindingSet::restore_stock(&WriteGate::new(&d).unwrap(), Store::Volatile).unwrap();
    assert!(out.is_clean(), "{out:?}");
    assert_eq!(out.written.len(), d.def.buttons.len());
    let sent = m.args_sent(2, 0x0C);
    assert_eq!(sent.len(), d.def.buttons.len());
    for (spec, s) in d.def.buttons.iter().zip(&sent) {
        assert_eq!(
            &s[..10],
            &[0, spec.id, 0, 2, 1, 0, spec.stock_usage, 0, 0, 0]
        );
    }
}

#[test]
fn restore_stock_undoes_earlier_binds() {
    let _l = n2_testkit::lock();
    let m = mock();
    let d = naga(&m);
    let gate = WriteGate::new(&d).unwrap();
    set_of(&[(0x40, "a"), (0x4B, "ctrl+z")])
        .apply(&gate, Store::Volatile, false)
        .unwrap();
    assert!(
        BindingSet::restore_stock(&gate, Store::Volatile)
            .unwrap()
            .is_clean()
    );
    for spec in &d.def.buttons {
        assert_eq!(
            read_record(&d, ButtonSlot::Direct, Button(spec.id)).unwrap(),
            stock(spec.stock_usage),
            "button {}",
            spec.id
        );
    }
}

#[test]
fn capture_reads_every_button_back() {
    let _l = n2_testkit::lock();
    let m = mock();
    let d = naga(&m);
    let set = set_of(&[(0x40, "alt+f4"), (0x45, "ctrl+c")]);
    set.apply(&WriteGate::new(&d).unwrap(), Store::Volatile, false)
        .unwrap();
    let (got, warnings) = BindingSet::capture(&d, ButtonSlot::Direct).unwrap();
    assert!(warnings.is_empty(), "{warnings:?}");
    assert_eq!(got.len(), d.def.buttons.len(), "one bind per listed button");
    assert_eq!(got.get(Button(0x40)), set.get(Button(0x40)));
    assert_eq!(got.get(Button(0x45)), set.get(Button(0x45)));
    let untouched = &d.def.buttons[2];
    assert_eq!(
        got.get(Button(untouched.id)),
        Some(Output::Key {
            mods: 0,
            usage: untouched.stock_usage
        })
    );
}

#[test]
fn capture_names_records_it_cannot_model() {
    let _l = n2_testkit::lock();
    let m = Arc::new(
        MockDevice::razer(0xA7, "x")
            .stateful((0x00, 0x04), (0x00, 0x84))
            .answering(0x02, 0x8C, &[0, 0x40, 0, 0x0A, 1, 5]),
    );
    let mut def = builtin_def("naga").unwrap();
    def.buttons.truncate(1);
    let d = Device::with_transport(def, 0xA7, Box::new(m.handle())).with_poll(PollPolicy::TEST);
    let (got, warnings) = BindingSet::capture(&d, ButtonSlot::Direct).unwrap();
    assert!(got.is_empty());
    assert_eq!(warnings.len(), 1);
    assert!(warnings[0].contains("unmodelled"), "{warnings:?}");
}
