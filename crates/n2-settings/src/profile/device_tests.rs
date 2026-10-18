//! Profile apply / capture / backup against a mock Naga whose writable registers are stateful
//! set/get pairs kept per plane (and per button), like the firmware: a write becomes visible to
//! the getter of the same plane only, so the gate read-back verify runs for real.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use crate::Look;
use crate::bindings::{BindingSet, Button, read_record};
use crate::profile::backup::Backup;
use crate::profile::{ApplyOptions, Profile};
use n2_data::{Rgb, Store};
use n2_device::{Device, PollPolicy, builtin_def, read};
use n2_device::{WriteGate, set_writes_paused};
use n2_testkit::MockDevice;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

const FAST: PollPolicy = PollPolicy {
    interval: Duration::from_millis(1),
    polls: 24,
    rearm_every: 12,
};

struct Unpause;
impl Drop for Unpause {
    fn drop(&mut self) {
        set_writes_paused(false);
    }
}

struct Tmp(PathBuf);
impl Tmp {
    fn new(tag: &str) -> Tmp {
        let p = std::env::temp_dir().join(format!("n2-prof-dev-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&p);
        Tmp(p)
    }
}
impl Drop for Tmp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Every listed button starts on its factory record in the direct profile.
fn mock() -> Arc<MockDevice> {
    let mut m = MockDevice::razer(0xA7, "Naga")
        .stateful_keyed((0x04, 0x05), (0x04, 0x85), 1)
        .stateful_keyed((0x04, 0x06), (0x04, 0x86), 1)
        .stateful((0x00, 0x05), (0x00, 0x85))
        .stateful_keyed((0x0F, 0x04), (0x0F, 0x84), 2)
        .stateful_keyed((0x02, 0x0C), (0x02, 0x8C), 3)
        .stateful((0x00, 0x04), (0x00, 0x84))
        .stateful((0x0F, 0x02), (0x0F, 0x82))
        .answering(0x0F, 0x03, &[]);
    for b in builtin_def("naga").unwrap().buttons {
        m = m.seeding((0x02, 0x8C), &[0, b.id, 0, 2, 1, 0, b.stock_usage]);
    }
    Arc::new(m)
}

fn naga(m: &Arc<MockDevice>) -> Device {
    Device::with_transport(builtin_def("naga").unwrap(), 0xA7, Box::new(m.handle())).with_poll(FAST)
}

fn one_bind(out: &str) -> BindingSet {
    let mut b = BindingSet::new();
    b.bind(Button(0x40), out.parse().unwrap());
    b
}

fn profile(persist: bool) -> Profile {
    Profile {
        name: "work".into(),
        dpi: Some(1600),
        dpi_stages: vec![800, 1600],
        polling_hz: Some(500),
        brightness: Some(40),
        look: Some(Look::solid("red", Rgb::new(255, 0, 0))),
        bindings: Some(one_bind("ctrl+s")),
        persist,
    }
}

#[test]
fn apply_volatile_lands_everything_and_capture_reads_it_back() {
    let _l = n2_testkit::lock();
    let m = mock();
    let d = naga(&m);
    let p = profile(false);
    let r = p.apply(&d, &ApplyOptions::default()).unwrap();
    assert!(r.is_complete(), "{r}");
    assert_eq!(r.applied.len(), 5, "{r}");
    assert!(
        r.applied[0].starts_with("dpi stages 800/1600 active 1"),
        "{r}"
    );
    assert!(r.applied.contains(&"polling 500 Hz".to_string()), "{r}");

    let got = Profile::capture(&d, "snap", Store::Volatile);
    assert!(got.warnings.is_empty(), "{:?}", got.warnings);
    let c = got.profile;
    assert_eq!(c.dpi_stages, vec![800, 1600]);
    assert_eq!(c.dpi, Some(1600));
    assert_eq!(c.polling_hz, Some(500));
    assert_eq!(c.brightness, Some(40));
    assert_eq!(
        c.bindings.as_ref().unwrap().get(Button(0x40)),
        p.bindings.as_ref().unwrap().get(Button(0x40))
    );
    assert!(c.look.is_none(), "lighting cannot be read back");
    // Apart from the look, the captured profile differs from the applied one only by the
    // factory binds of the buttons the profile does not mention.
    let fields: Vec<String> = p.diff(&c).into_iter().map(|c| c.field).collect();
    assert_eq!(fields[0], "look");
    assert!(
        fields[1..]
            .iter()
            .all(|f| f.starts_with("bind.") && f != "bind.64"),
        "{fields:?}"
    );
    assert_eq!(fields.len(), d.def.buttons.len(), "{fields:?}");
}

#[test]
fn persist_lands_on_both_planes_and_volatile_leaves_the_onboard_plane_alone() {
    let _l = n2_testkit::lock();
    let m = mock();
    let d = naga(&m);
    let mut p = Profile::new("x");
    p.dpi_stages = vec![800, 3200];
    p.dpi = Some(3200);
    p.brightness = Some(60);
    p.persist = true;
    assert!(p.apply(&d, &ApplyOptions::default()).unwrap().is_complete());
    for plane in [Store::Volatile, Store::Persist] {
        let t = read::dpi_stages(&d, plane).unwrap();
        assert_eq!((t.stages.len(), t.active), (2, Some(1)), "{plane:?}");
    }
    // A later session-only apply changes the live plane and leaves the onboard one as it was.
    let mut q = Profile::new("y");
    q.dpi_stages = vec![400];
    assert!(q.apply(&d, &ApplyOptions::default()).unwrap().is_complete());
    assert_eq!(
        read::dpi_stages(&d, Store::Volatile).unwrap().stages.len(),
        1
    );
    assert_eq!(
        read::dpi_stages(&d, Store::Persist).unwrap().stages.len(),
        2
    );
    // Capture reads the plane it is asked for, and records it.
    let live = Profile::capture(&d, "snap", Store::Volatile).profile;
    assert_eq!((live.dpi_stages, live.persist), (vec![400], false));
    let onboard = Profile::capture(&d, "snap", Store::Persist);
    // (polling was never written to this phantom, so only its read may fail)
    assert!(
        onboard.warnings.iter().all(|w| w.starts_with("polling")),
        "{:?}",
        onboard.warnings
    );
    let onboard = onboard.profile;
    assert_eq!(onboard.dpi_stages, vec![800, 3200]);
    assert_eq!((onboard.dpi, onboard.brightness), (Some(3200), Some(60)));
    assert!(onboard.persist);
}

#[test]
fn per_key_look_paints_a_custom_frame() {
    let _l = n2_testkit::lock();
    let m = mock();
    let d = naga(&m);
    let mut look = Look::named("one");
    look.set_key(0, Rgb::WHITE);
    let mut p = Profile::new("x");
    p.look = Some(look);
    p.persist = true;
    let r = p.apply(&d, &ApplyOptions::default()).unwrap();
    assert!(r.is_complete(), "{r}");
    assert_eq!(r.applied.len(), 1, "{r}");
    assert!(r.applied[0].starts_with("per-key look"), "{r}");
    assert!(
        r.applied[0].contains("live only"),
        "a per-key map is never persisted: {r}"
    );
    let row = &m.args_sent(0x0F, 0x03)[0];
    assert_eq!(
        &row[5..11],
        &[255, 255, 255, 0, 0, 0],
        "LED 0 white, LED 1 black background"
    );
    assert_eq!(
        &m.args_sent(0x0F, 0x02).last().unwrap()[..3],
        &[0, 4, 8],
        "then displayed volatile"
    );
}

#[test]
fn bad_ranges_fail_before_anything_hits_the_wire() {
    let _l = n2_testkit::lock();
    let m = mock();
    let d = naga(&m);
    let mut p = profile(false);
    p.brightness = Some(101);
    assert!(p.apply(&d, &ApplyOptions::default()).is_err());
    assert!(m.asked().is_empty());
}

#[test]
fn paused_writes_fail_apply() {
    let _l = n2_testkit::lock();
    let _u = Unpause;
    let m = mock();
    let d = naga(&m);
    set_writes_paused(true);
    assert!(profile(false).apply(&d, &ApplyOptions::default()).is_err());
    assert!(m.asked().is_empty());
}

#[test]
fn one_failing_field_is_skipped_and_the_rest_still_apply() {
    let _l = n2_testkit::lock();
    let m = Arc::new(
        MockDevice::razer(0xA7, "Naga")
            .stateful((0x04, 0x05), (0x04, 0x85))
            .refusing(0x0F, 0x04, 3)
            .stateful((0x00, 0x04), (0x00, 0x84)),
    );
    let d = naga(&m);
    let mut p = Profile::new("x");
    p.dpi = Some(800);
    p.brightness = Some(30);
    let r = p.apply(&d, &ApplyOptions::default()).unwrap();
    assert_eq!(r.applied.len(), 1, "{r}");
    assert_eq!(r.skipped.len(), 1, "{r}");
    assert_eq!(r.skipped[0].0, "brightness");
}

#[test]
fn unverified_bindings_are_skipped_unless_allowed() {
    let _l = n2_testkit::lock();
    let m = mock();
    let d = naga(&m);
    let mut p = Profile::new("x");
    p.bindings = Some(one_bind("mouse:back"));
    let r = p.apply(&d, &ApplyOptions::default()).unwrap();
    assert_eq!(r.skipped.len(), 1, "{r}");
    assert!(r.skipped[0].1.contains("not hardware-verified"));
    assert!(m.args_sent(2, 0x0C).is_empty());
    let r = p
        .apply(
            &d,
            &ApplyOptions {
                allow_unverified: true,
                ..ApplyOptions::default()
            },
        )
        .unwrap();
    assert!(r.is_complete(), "{r}");
}

#[test]
fn backup_is_taken_before_bindings_and_restores_the_old_record() {
    let _l = n2_testkit::lock();
    let tmp = Tmp::new("bk");
    let m = mock();
    let d = naga(&m);
    let before = crate::bindings::record::encode("x".parse().unwrap());
    WriteGate::new(&d)
        .unwrap()
        .write_button(0x40, before, Store::Volatile)
        .unwrap();

    let mut p = Profile::new("x");
    p.bindings = Some(one_bind("ctrl+s"));
    let opts = ApplyOptions {
        backup_dir: Some(tmp.0.clone()),
        ..ApplyOptions::default()
    };
    let r = p.apply(&d, &opts).unwrap();
    assert!(r.is_complete(), "{r}");
    let path = r.backup.unwrap();
    assert_ne!(read_record(&d, 0, Button(0x40)).unwrap(), before);

    let bk = Backup::load(&path).unwrap();
    assert_eq!(bk.pid, 0xA7);
    assert_eq!(bk.buttons.len(), d.def.buttons.len());
    let out = bk
        .restore(&WriteGate::new(&d).unwrap(), Store::Volatile)
        .unwrap();
    assert!(out.is_clean(), "{out:?}");
    assert_eq!(read_record(&d, 0, Button(0x40)).unwrap(), before);
}

#[test]
fn bindings_are_not_written_when_the_backup_cannot_be_made() {
    let _l = n2_testkit::lock();
    let tmp = Tmp::new("nobk");
    std::fs::create_dir_all(&tmp.0).unwrap();
    let blocker = tmp.0.join("file");
    std::fs::write(&blocker, "x").unwrap(); // a file where the backup dir should be
    let m = mock();
    let d = naga(&m);
    let mut p = Profile::new("x");
    p.bindings = Some(one_bind("a"));
    let r = p
        .apply(
            &d,
            &ApplyOptions {
                backup_dir: Some(blocker),
                ..ApplyOptions::default()
            },
        )
        .unwrap();
    assert_eq!(r.skipped.len(), 1, "{r}");
    assert!(r.skipped[0].1.contains("back up"), "{r}");
    assert!(m.args_sent(2, 0x0C).is_empty());
}

#[test]
fn restore_refuses_a_backup_for_another_device() {
    let _l = n2_testkit::lock();
    let m = mock();
    let d = naga(&m);
    let bk = Backup {
        device: "x".into(),
        pid: 0x1234,
        unix_time: 1,
        slot: 0,
        buttons: Vec::new(),
    };
    assert!(
        bk.restore(&WriteGate::new(&d).unwrap(), Store::Volatile)
            .is_err()
    );
}

#[test]
fn capture_reports_unreadable_settings_instead_of_failing() {
    let _l = n2_testkit::lock();
    let m = Arc::new(MockDevice::razer(0xA7, "Naga"));
    let d = naga(&m);
    let got = Profile::capture(&d, "none", Store::Volatile);
    assert!(got.profile.is_empty());
    assert!(!got.warnings.is_empty());
}
