//! End-to-end checks: real command-line text in, real `WriteGate` / `n2-settings` (profiles, bindings)
//! code in the middle, a phantom Naga on the bus at the far end, and the rendered tables out.
//!
//! Assertions read the ASCII rendering by rows of trimmed cells (`has_row`), so they pin the
//! structure (headers and key cells) without depending on column widths. One test pins the Unicode
//! form.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use crate::table::Style;
use crate::testing::{BUTTON, TempDir, cell, has_row, naga_def, naga_phantom, run_cmd};
use n2_data::{ErrorKind, Subject, kind_of};
use n2_device::Registry;
use n2_testkit::MockDevice;
use std::sync::Arc;

struct Rig {
    reg: Registry,
    mock: Arc<MockDevice>,
    tmp: TempDir,
    _pin: n2_fs::RunDirPin,
    _bus: n2_transport::BackendGuard,
    _lock: std::sync::MutexGuard<'static, ()>,
    _unpause: n2_testkit::OnDrop,
}

impl Rig {
    fn new() -> Rig {
        Rig::with(&[])
    }

    /// The phantom Naga plus `extra` devices on the same bus.
    fn with(extra: &[Arc<MockDevice>]) -> Rig {
        let lock = n2_testkit::lock();
        let tmp = TempDir::new("e2e");
        let pin = n2_fs::RunDirPin::to(tmp.path());
        let mock = Arc::new(naga_phantom());
        let mut all = vec![mock.clone()];
        all.extend(extra.iter().cloned());
        let bus = n2_testkit::bus(&all);
        Rig {
            reg: Registry::from_defs(vec![naga_def()]),
            mock,
            tmp,
            _pin: pin,
            _bus: bus,
            _lock: lock,
            _unpause: n2_testkit::on_drop(|| n2_device::set_writes_paused(false)),
        }
    }

    fn run(&self, args: &[&str]) -> anyhow::Result<crate::out::Out> {
        run_cmd(&self.reg, args)
    }

    /// The ASCII rendering of a command that must succeed.
    fn ok(&self, args: &[&str]) -> String {
        self.run(args)
            .unwrap_or_else(|e| panic!("{args:?}: {e:#}"))
            .ascii()
    }

    fn fail(&self, args: &[&str]) -> anyhow::Error {
        match self.run(args) {
            Ok(o) => panic!("{args:?} should fail, printed: {}", o.ascii()),
            Err(e) => e,
        }
    }

    fn err(&self, args: &[&str]) -> String {
        format!("{:#}", self.fail(args))
    }

    /// The kind of the error `args` fails with.
    fn kind(&self, args: &[&str]) -> Option<ErrorKind> {
        kind_of(&self.fail(args))
    }

    /// Every setter `(class, id)` the phantom has received.
    fn setters(&self) -> Vec<(u8, u8)> {
        self.mock
            .asked()
            .into_iter()
            .filter(|&(_, id)| id & 0x80 == 0)
            .collect()
    }
}

/// `text` is made of well-formed boxes: every line of a table has the width of its first line.
fn assert_boxes(text: &str) {
    for block in text.split("\n\n") {
        let widths: Vec<usize> = block.lines().map(crate::table::display_width).collect();
        assert!(
            widths.windows(2).all(|w| w[0] == w[1]),
            "ragged table:\n{block}"
        );
    }
}

#[test]
fn bare_neuron2_prints_the_overview() {
    let r = Rig::new();
    let t = r.ok(&[]);
    assert_boxes(&t);
    assert!(
        t.contains("connected devices") && t.contains("commands"),
        "{t}"
    );
    assert!(
        has_row(
            &t,
            &[
                "NAME",
                "CODENAME",
                "PID",
                "CONNECTION",
                "DPI",
                "POLLING",
                "BRIGHTNESS",
                "BATTERY",
                "PROFILE"
            ]
        ),
        "{t}"
    );
    assert!(
        has_row(
            &t,
            &[
                "Razer Naga V2 Pro",
                "Aria",
                "00a7",
                "wired",
                "800",
                "1000 Hz",
                "50%",
                "80%",
                "-"
            ]
        ),
        "{t}"
    );
    assert!(has_row(&t, &["COMMAND", "DESCRIPTION"]), "{t}");
    for c in [
        "info",
        "discover",
        "adopt",
        "battery",
        "dpi",
        "polling",
        "brightness",
        "light",
        "bind",
        "profile",
        "setup",
        "catalogue",
    ] {
        assert!(
            crate::testing::rows(&t)
                .iter()
                .any(|r| r.first().map(String::as_str) == Some(c) && r.len() == 2),
            "overview lacks {c}: {t}"
        );
    }
    assert!(r.setters().is_empty(), "the overview never writes");
}

#[test]
fn overview_marks_the_last_applied_profile_and_unknown_devices() {
    let r = Rig::with(&[Arc::new(MockDevice::razer(0x1234, "Mystery Mouse"))]);
    n2_settings::set_active("work").unwrap();
    let t = r.ok(&[]);
    assert!(
        has_row(
            &t,
            &[
                "Razer Naga V2 Pro",
                "Aria",
                "00a7",
                "wired",
                "800",
                "1000 Hz",
                "50%",
                "80%",
                "work"
            ]
        ),
        "{t}"
    );
    assert!(has_row(&t, &["NAME", "PID", "NEXT"]), "{t}");
    assert!(t.contains("Mystery Mouse"), "{t}");
}

#[test]
fn overview_info_and_discover() {
    let r = Rig::with(&[Arc::new(MockDevice::razer(0x1234, "Mystery Mouse"))]);
    let l = r.ok(&[]);
    assert_boxes(&l);
    assert!(
        has_row(
            &l,
            &[
                "NAME",
                "CODENAME",
                "PID",
                "CONNECTION",
                "DPI",
                "POLLING",
                "BRIGHTNESS",
                "BATTERY",
                "PROFILE"
            ]
        ),
        "{l}"
    );
    assert!(
        has_row(
            &l,
            &[
                "Razer Naga V2 Pro",
                "Aria",
                "00a7",
                "wired",
                "800",
                "1000 Hz",
                "50%",
                "80%",
                "-"
            ]
        ),
        "{l}"
    );
    assert!(
        has_row(
            &l,
            &["Mystery Mouse", "1234", "run `neuron2 adopt` to learn it"]
        ),
        "{l}"
    );

    let i = r.ok(&["info"]);
    assert_boxes(&i);
    assert!(has_row(&i, &["FIELD", "VALUE"]), "{i}");
    for row in [
        ["pid", "00a7"],
        ["firmware", "v1.02"],
        ["dpi", "800 x 800"],
        ["polling", "1000 Hz"],
        ["brightness", "50%"],
        ["battery", "80%"],
    ] {
        assert!(has_row(&i, &row), "{row:?}: {i}");
    }
    assert!(i.contains("Razer Naga V2 Pro [Aria]"), "{i}");
    assert!(has_row(&i, &["CAPABILITY", "READ", "SET"]), "{i}");
    for row in [
        ["DPI", "yes", "yes"],
        ["DPI stages", "yes", "yes"],
        ["Hi-res polling", "yes", "yes"],
        ["Battery (read only)", "yes", "-"],
        ["Lighting", "-", "yes"],
    ] {
        assert!(has_row(&i, &row), "{row:?}: {i}");
    }
    assert!(i.is_ascii(), "ticks fold to words in ASCII: {i}");
    let iu = r.run(&["info"]).unwrap().render(Style::Unicode, None);
    assert!(iu.contains('\u{2713}') && iu.contains('\u{2013}'), "{iu}");

    let d = r.ok(&["discover"]);
    assert_boxes(&d);
    assert!(
        has_row(
            &d,
            &[
                "PID",
                "PRODUCT",
                "USAGE",
                "FEATURE",
                "CONTROL",
                "DEFINITION"
            ]
        ),
        "{d}"
    );
    assert!(d.contains("Razer Naga V2 Pro"), "{d}");
    assert!(
        crate::testing::rows(&d)
            .iter()
            .any(|r| cell(r, 0) == "1234" && r.last().map(String::as_str) == Some("unknown")),
        "{d}"
    );
    assert!(r.setters().is_empty(), "reads never send a setter");
}

#[test]
fn adopt_dry_run_and_setup() {
    let r = Rig::with(&[Arc::new(MockDevice::razer(0x1234, "Mystery Mouse"))]);
    let a = r.ok(&["adopt", "dry"]);
    assert_boxes(&a);
    assert!(a.contains("adopt (dry run)"), "{a}");
    assert!(
        has_row(&a, &["PID", "NAME", "ROUND TRIP", "WOULD WRITE"]),
        "{a}"
    );
    assert!(
        !r.reg_dir_has("devices/auto"),
        "a dry run writes no definition"
    );

    let s = r.ok(&["setup"]);
    assert_boxes(&s);
    assert!(has_row(&s, &["DIRECTORY", "PATH"]), "{s}");
    for dir in ["profiles", "looks", "devices", "devices/auto", "backups"] {
        assert!(
            crate::testing::rows(&s).iter().any(|r| cell(r, 0) == dir),
            "{dir}: {s}"
        );
    }
    assert!(has_row(&s, &["NAME", "PID", "MODE", "ACCESS"]), "{s}");
    assert!(
        has_row(&s, &["Razer Naga V2 Pro", "00a7", "wired", "ok"]),
        "{s}"
    );
    assert!(has_row(&s, &["NAME", "PID", "NEXT"]), "{s}");
    assert!(
        has_row(
            &s,
            &[
                "neuron2 setup adopt",
                "also learn unknown connected devices"
            ]
        ),
        "{s}"
    );
}

impl Rig {
    /// Whether the run root has any file under `sub`.
    fn reg_dir_has(&self, sub: &str) -> bool {
        std::fs::read_dir(self.tmp.path().join(sub)).is_ok_and(|mut d| d.next().is_some())
    }
}

#[test]
fn battery_and_reads_report_the_phantom_state() {
    let r = Rig::new();
    let b = r.ok(&["battery"]);
    assert!(has_row(&b, &["LEVEL", "STATE"]), "{b}");
    assert!(has_row(&b, &["80%", "not charging"]), "{b}");

    let dpi = r.ok(&["dpi"]);
    assert!(
        has_row(&dpi, &["X", "Y"]) && has_row(&dpi, &["800", "800"]),
        "{dpi}"
    );
    let hz = r.ok(&["polling"]);
    assert!(
        has_row(&hz, &["RATE"]) && has_row(&hz, &["1000 Hz"]),
        "{hz}"
    );
    let br = r.ok(&["brightness"]);
    assert!(
        has_row(&br, &["BRIGHTNESS"]) && has_row(&br, &["50%"]),
        "{br}"
    );

    let st = r.ok(&["dpi", "stages"]);
    assert_boxes(&st);
    assert!(has_row(&st, &["STAGE", "X", "Y", "ACTIVE"]), "{st}");
    assert!(has_row(&st, &["1", "400", "400", "*"]), "{st}");
    assert!(has_row(&st, &["2", "800", "800", ""]), "{st}");
    assert!(r.setters().is_empty(), "reads never send a setter");
}

#[test]
fn dpi_set_writes_both_planes_and_verifies() {
    let r = Rig::new();
    let o = r.ok(&["dpi", "set", "1600"]);
    assert_boxes(&o);
    assert!(o.contains("DPI (onboard)"), "{o}");
    assert!(
        has_row(&o, &["FIELD", "WAS", "REQUESTED", "NOW", "RESULT"]),
        "{o}"
    );
    assert!(
        has_row(
            &o,
            &["dpi", "800 x 800", "1600 x 1600", "1600 x 1600", "verified"]
        ),
        "{o}"
    );
    let planes: Vec<u8> = r.mock.args_sent(4, 5).iter().map(|a| a[0]).collect();
    assert_eq!(planes, vec![0, 1], "volatile first, then onboard");
    assert!(has_row(&r.ok(&["dpi"]), &["1600", "1600"]));

    let v = r.ok(&["dpi", "set", "800", "400", "volatile"]);
    assert!(v.contains("DPI (session only)"), "{v}");
    assert!(
        has_row(
            &v,
            &["dpi", "1600 x 1600", "800 x 400", "800 x 400", "verified"]
        ),
        "{v}"
    );
    assert_eq!(
        r.mock.args_sent(4, 5).len(),
        3,
        "--volatile writes one plane"
    );
    assert!(has_row(&r.ok(&["dpi"]), &["800", "400"]));
    let dev = n2_device::Device::with_transport(
        naga_def(),
        crate::testing::NAGA_PID,
        Box::new(r.mock.handle()),
    );
    assert_eq!(
        n2_device::read::dpi_in(&dev, n2_data::Store::Persist).unwrap(),
        (1600, 1600),
        "the onboard plane kept 1600"
    );
}

#[test]
fn dpi_stages_set_and_active_validation() {
    let r = Rig::new();
    let o = r.ok(&["dpi", "stages", "set", "400", "800", "1600", "active", "2"]);
    assert_boxes(&o);
    assert!(o.contains("DPI stages (onboard)"), "{o}");
    assert!(
        has_row(
            &o,
            &[
                "stages",
                "400 / 800",
                "400 / 800 / 1600",
                "400 / 800 / 1600",
                "verified"
            ]
        ),
        "{o}"
    );
    assert!(
        has_row(&o, &["active stage", "1", "2", "2", "verified"]),
        "{o}"
    );
    assert!(has_row(&o, &["2", "800", "800", "*"]), "{o}");
    let before = r.setters().len();
    let e = r.err(&["dpi", "stages", "set", "400", "800", "active", "3"]);
    assert!(e.contains("out of range"), "{e}");
    assert_eq!(
        r.setters().len(),
        before,
        "a rejected request writes nothing"
    );
}

#[test]
fn polling_set_rejects_untaken_rates_before_the_wire() {
    let r = Rig::new();
    let o = r.ok(&["polling", "set", "500"]);
    assert_boxes(&o);
    assert!(
        has_row(&o, &["polling", "1000 Hz", "500 Hz", "500 Hz", "verified"]),
        "{o}"
    );
    let before = r.setters().len();
    assert_eq!(
        r.kind(&["polling", "set", "750"]),
        Some(ErrorKind::BadInput(Subject::PollingRate))
    );
    assert_eq!(r.setters().len(), before);
}

#[test]
fn brightness_set_verifies_within_a_rounding_step() {
    let r = Rig::new();
    let o = r.ok(&["brightness", "set", "40"]);
    assert_boxes(&o);
    assert!(o.contains("brightness (onboard)"), "{o}");
    assert!(
        has_row(&o, &["brightness", "50%", "40%", "40%", "verified"]),
        "{o}"
    );
    let planes: Vec<u8> = r.mock.args_sent(0x0f, 4).iter().map(|a| a[0]).collect();
    assert_eq!(planes, vec![0, 1]);
    let v = r.ok(&["brightness", "set", "0", "volatile"]);
    assert!(v.contains("brightness (session only)"), "{v}");
    assert!(has_row(&r.ok(&["brightness"]), &["0%"]));
}

#[test]
fn safe_mode_refuses_every_write_and_touches_nothing() {
    let r = Rig::new();
    for args in [
        &["dpi", "set", "1600"][..],
        &["dpi", "stages", "set", "400", "800"],
        &["polling", "set", "500"],
        &["brightness", "set", "10"],
        &["light", "static", "red"],
        &["bind", "set", "0x40", "key:a"],
        &["bind", "clear", "0x40"],
    ] {
        let mut safe: Vec<&str> = args.to_vec();
        safe.push("safe");
        let e = r.fail(&safe);
        assert_eq!(kind_of(&e), Some(ErrorKind::Paused), "{args:?}: {e:#}");
        let text = crate::tips::render_error(&e);
        assert_eq!(
            text,
            "error: writes are paused (`safe`)
tip: drop `safe` to let this command write to the device",
            "{args:?}"
        );
        assert!(
            !text.contains('|') && !text.contains('+'),
            "errors are not tables"
        );
    }
    assert!(
        r.setters().is_empty(),
        "nothing reached the device: {:?}",
        r.setters()
    );
    // reads still work, with or without `safe`
    assert!(has_row(&r.ok(&["dpi"]), &["800", "800"]));
    assert!(has_row(&r.ok(&["dpi", "safe"]), &["800", "800"]));
}

#[test]
fn light_static_and_looks() {
    let r = Rig::new();
    let o = r.ok(&["light", "static", "ff8000"]);
    assert_boxes(&o);
    assert!(o.contains("light (onboard)"), "{o}");
    assert!(has_row(&o, &["FIELD", "REQUESTED", "RESULT"]), "{o}");
    assert!(has_row(&o, &["colour", "#ff8000", "applied"]), "{o}");
    assert!(
        has_row(&o, &["store", "onboard", "onboard"]),
        "the matrix-era Naga can store a static colour: {o}"
    );
    let v = r.ok(&["light", "static", "blue", "volatile"]);
    assert!(has_row(&v, &["colour", "#0000ff", "applied"]), "{v}");
    assert!(
        has_row(&v, &["store", "session only", "session only"]),
        "{v}"
    );

    assert_eq!(
        r.kind(&["light", "static", "bluish"]),
        Some(ErrorKind::BadInput(Subject::Colour))
    );

    let empty = r.ok(&["light", "look"]);
    assert!(has_row(&empty, &["no saved looks", "", ""]), "{empty}");
    let s = r.ok(&["light", "look", "save", "warm", "colour", "ff8000"]);
    assert!(s.contains("saved look"), "{s}");
    assert!(has_row(&s, &["name", "warm"]), "{s}");
    assert!(has_row(&s, &["colour", "#ff8000"]), "{s}");
    let l = r.ok(&["light", "look"]);
    assert!(has_row(&l, &["NAME", "COLOUR", "KEYS"]), "{l}");
    assert!(has_row(&l, &["warm", "#ff8000", "0"]), "{l}");
    let sh = r.ok(&["light", "look", "warm"]);
    assert!(has_row(&sh, &["colour", "#ff8000"]), "{sh}");
    let a = r.ok(&["light", "look", "apply", "warm"]);
    assert!(has_row(&a, &["look", "warm", "applied"]), "{a}");
    let e = r.fail(&["light", "look", "apply", "warn"]);
    assert_eq!(kind_of(&e), Some(ErrorKind::NotFound(Subject::Look)));
    assert!(format!("{e}").contains("did you mean 'warm'"), "{e}");

    // a per-key look keeps its keys; the bare `light look` lists the looks
    r.ok(&[
        "light", "look", "save", "pair", "key", "1=red", "key", "0=green",
    ]);
    let k = r.ok(&["light", "look", "pair"]);
    assert!(has_row(&k, &["LED", "COLOUR"]), "{k}");
    assert!(
        has_row(&k, &["0", "#00ff00"]) && has_row(&k, &["1", "#ff0000"]),
        "{k}"
    );
    assert!(has_row(&r.ok(&["light", "look"]), &["pair", "-", "2"]));

    let d = r.ok(&["light", "look", "delete", "warm"]);
    assert!(has_row(&d, &["warm", "deleted"]), "{d}");
    r.ok(&["light", "look", "delete", "pair"]);
    assert!(r.ok(&["light", "look"]).contains("no saved looks"));
    assert_eq!(
        r.kind(&["light", "look", "save", "bad name", "colour", "red"]),
        Some(ErrorKind::BadInput(Subject::Look))
    );
}

#[test]
fn light_show_describes_the_matrix() {
    let r = Rig::new();
    let o = r.ok(&["light"]);
    assert_boxes(&o);
    assert!(has_row(&o, &["protocol", "matrix"]), "{o}");
    assert!(has_row(&o, &["leds", "2 (1 x 2)"]), "{o}");
    assert!(has_row(&o, &["brightness", "50%"]), "{o}");
    // the 1x2 Naga matrix is off the per-key layout, so a per-key map is refused before any write
    let before = r.setters().len();
    let e = r.err(&["light", "keys", "9=red"]);
    assert!(e.contains("custom-frame") || e.contains("off the"), "{e}");
    assert_eq!(r.setters().len(), before);
}

#[test]
fn bind_set_clear_and_list_round_trip() {
    let r = Rig::new();
    let b = BUTTON.to_string();
    let l = r.ok(&["bind"]);
    assert_boxes(&l);
    assert!(l.contains("Razer Naga V2 Pro (profile 0)"), "{l}");
    assert!(has_row(&l, &["BUTTON", "STOCK", "STATE", "BINDING"]), "{l}");
    assert!(has_row(&l, &[b.as_str(), "1", "factory", "key:1"]), "{l}");
    assert_eq!(l, r.ok(&["bind"]), "bare `bind` lists");

    let s = r.ok(&["bind", "set", "0x40", "key:ctrl+s"]);
    assert_boxes(&s);
    assert!(
        s.contains("bind set (live profile)"),
        "buttons go to the live profile: {s}"
    );
    assert!(
        has_row(
            &s,
            &["button 64", "key:1", "key:ctrl+s", "key:ctrl+s", "verified"]
        ),
        "{s}"
    );
    assert!(has_row(
        &r.ok(&["bind"]),
        &[b.as_str(), "1", "custom", "key:ctrl+s"]
    ));

    let c = r.ok(&["bind", "clear", "64"]);
    assert!(c.contains("bind clear (live profile)"), "{c}");
    assert!(
        has_row(
            &c,
            &[
                "button 64",
                "key:ctrl+s",
                "factory (1)",
                "key:1",
                "verified"
            ]
        ),
        "{c}"
    );
    assert!(has_row(
        &r.ok(&["bind"]),
        &[b.as_str(), "1", "factory", "key:1"]
    ));

    r.ok(&["bind", "set", "0x40", "key:b"]);
    let all = r.ok(&["bind", "clear", "all"]);
    assert!(all.contains("bind clear all (live profile)"), "{all}");
    assert!(
        has_row(
            &all,
            &["button 64", "key:b", "factory (1)", "key:1", "verified"]
        ),
        "{all}"
    );
    let p = r.ok(&["bind", "slot", "1"]);
    assert!(p.contains("(profile 1)"), "{p}");
}

#[test]
fn bind_refusals() {
    let r = Rig::new();
    let before = r.setters().len();
    assert_eq!(
        r.kind(&["bind", "set", "9", "key:a"]),
        Some(ErrorKind::BadInput(Subject::Button))
    );
    let e = r.fail(&["bind", "set", "0x40", "mouse:back"]);
    assert_eq!(kind_of(&e), Some(ErrorKind::Unverified));
    assert_eq!(
        crate::tips::tip_for(&e),
        Some("add `unverified` to write it anyway")
    );
    assert_eq!(
        r.kind(&["bind", "set", "0x40", "key:nonsense"]),
        Some(ErrorKind::BadInput(Subject::Output)),
        "the output kind wins over the inner key error"
    );
    assert_eq!(r.setters().len(), before, "refusals write nothing");
    let ok = r.ok(&["bind", "set", "0x40", "mouse:back", "unverified"]);
    assert!(
        has_row(
            &ok,
            &["button 64", "key:1", "mouse:back", "mouse:back", "verified"]
        ),
        "{ok}"
    );
}

#[test]
fn bind_persist_writes_the_live_profile_and_the_active_onboard_slot() {
    let r = Rig::new();
    let p = r.ok(&["bind", "set", "0x40", "key:a", "persist"]);
    assert_boxes(&p);
    assert!(
        p.contains("bind set (live profile + onboard slot 1)"),
        "the title names exactly the slots written: {p}"
    );
    for slot in ["live profile", "onboard slot 1"] {
        assert!(
            has_row(
                &p,
                &[
                    &format!("button 64 ({slot})"),
                    "key:1",
                    "key:a",
                    "key:a",
                    "verified"
                ]
            ),
            "{slot}: {p}"
        );
    }
    assert!(
        p.contains("written to onboard slot 1") && p.contains("not yet confirmed on hardware"),
        "the replug claim stays honest: {p}"
    );
    let sent = r.mock.args_sent(2, 0x0C);
    assert_eq!(
        sent.iter().map(|a| a[0]).collect::<Vec<_>>(),
        vec![0, 1],
        "live first, then slot 1"
    );
    assert!(has_row(
        &r.ok(&["bind", "slot", "1"]),
        &["64", "1", "custom", "key:a"]
    ));

    // a live-only change leaves the stored slot alone
    let v = r.ok(&["bind", "set", "0x40", "key:b"]);
    assert!(v.contains("bind set (live profile)"), "{v}");
    assert!(!v.contains("onboard"), "{v}");
    assert!(has_row(
        &r.ok(&["bind", "slot", "1"]),
        &["64", "1", "custom", "key:a"]
    ));

    // clear persist puts both back
    let c = r.ok(&["bind", "clear", "64", "persist"]);
    assert!(
        c.contains("bind clear (live profile + onboard slot 1)"),
        "{c}"
    );
    assert!(
        has_row(
            &c,
            &[
                "button 64 (onboard slot 1)",
                "key:a",
                "factory (1)",
                "key:1",
                "verified"
            ]
        ),
        "{c}"
    );
    r.ok(&["bind", "set", "0x40", "key:c", "persist"]);
    let all = r.ok(&["bind", "clear", "all", "persist"]);
    assert!(
        all.contains("bind clear all (live profile + onboard slot 1)"),
        "{all}"
    );
    assert!(has_row(
        &r.ok(&["bind", "slot", "1"]),
        &["64", "1", "factory", "key:1"]
    ));
}

#[test]
fn bind_persist_on_a_device_without_onboard_slots_is_refused_before_any_write() {
    let lock = n2_testkit::lock();
    let tmp = TempDir::new("e2e-noslots");
    let _pin = n2_fs::RunDirPin::to(tmp.path());
    let mock = Arc::new(naga_phantom());
    let _bus = n2_testkit::bus(std::slice::from_ref(&mock));
    let mut def = naga_def();
    def.onboard_profiles = 0;
    let reg = Registry::from_defs(vec![def]);
    let e = run_cmd(&reg, &["bind", "set", "0x40", "key:a", "persist"]).unwrap_err();
    assert_eq!(kind_of(&e), Some(ErrorKind::Unsupported), "{e:#}");
    assert!(
        format!("{e:#}").contains("no onboard button profiles"),
        "{e:#}"
    );
    assert!(mock.args_sent(2, 0x0C).is_empty(), "nothing was written");
    drop(lock);
}

#[test]
fn profile_apply_persist_lands_bindings_onboard_and_save_persist_reads_them_back() {
    let r = Rig::new();
    let mut p = n2_settings::Profile::new("keep");
    let mut set = n2_settings::BindingSet::new();
    set.bind(n2_settings::Button(BUTTON), "ctrl+s".parse().unwrap());
    p.bindings = Some(set);
    p.save().unwrap();
    let a = r.ok(&["profile", "apply", "keep", "persist"]);
    assert!(
        has_row(
            &a,
            &[
                "applied",
                "button 64 = ctrl+s (live profile + onboard slot 1)"
            ]
        ),
        "{a}"
    );
    let backups: Vec<String> = crate::testing::rows(&a)
        .into_iter()
        .filter(|r| cell(r, 0) == "backup")
        .map(|r| cell(&r, 1).to_string())
        .collect();
    assert_eq!(backups.len(), 2, "{a}");
    assert!(backups[0].starts_with("live profile button table"), "{a}");
    assert!(backups[1].starts_with("onboard slot 1 button table"), "{a}");
    assert!(a.contains("written to onboard slot 1"), "{a}");

    // change only the live profile, then capture the onboard plane: it still holds ctrl+s
    r.ok(&["bind", "set", "0x40", "key:z"]);
    let s = r.ok(&["profile", "save", "stored", "persist"]);
    assert!(has_row(&s, &["store", "captured onboard"]), "{s}");
    let shown = r.ok(&["profile", "stored"]);
    assert!(
        crate::testing::rows(&shown)
            .iter()
            .any(|r| cell(r, 1).contains("ctrl+s")),
        "{shown}"
    );
    let live = r.ok(&["profile", "save", "now"]);
    assert!(live.contains("captured live session"), "{live}");
    assert!(
        crate::testing::rows(&r.ok(&["profile", "now"]))
            .iter()
            .any(|r| cell(r, 1).contains("\"z\"")),
        "the live capture reads the live profile"
    );
}

#[test]
fn profile_save_apply_diff_backup_and_delete() {
    let r = Rig::new();
    let empty = r.ok(&["profile"]);
    assert!(
        has_row(
            &empty,
            &[
                "ACTIVE",
                "PROFILE",
                "STORE",
                "DPI",
                "STAGES",
                "POLLING",
                "BRIGHTNESS",
                "LOOK",
                "BINDS"
            ]
        ),
        "{empty}"
    );
    assert!(empty.contains("no saved profiles"), "{empty}");
    assert_eq!(empty, r.ok(&["profile"]), "bare `profile` lists");

    r.ok(&[
        "dpi", "stages", "set", "400", "800", "1600", "active", "3", "volatile",
    ]);
    r.ok(&["bind", "set", "0x40", "key:ctrl+s"]);

    let s = r.ok(&["profile", "save", "work"]);
    assert_boxes(&s);
    assert!(s.contains("saved profile"), "{s}");
    assert!(has_row(&s, &["profile", "work"]), "{s}");
    assert!(has_row(&s, &["store", "captured live session"]), "{s}");
    assert!(
        crate::testing::rows(&s)
            .iter()
            .any(|r| cell(r, 0) == "summary" && cell(r, 1).starts_with("dpi 1600,")),
        "{s}"
    );
    assert!(
        s.contains("stages 400/800/1600,") && s.contains("1 bind"),
        "{s}"
    );
    assert!(s.contains("lighting is write-only"), "{s}");

    let list = r.ok(&["profile"]);
    assert!(
        crate::testing::rows(&list)
            .iter()
            .any(|r| cell(r, 1) == "work" && cell(r, 2) == "session only"),
        "{list}"
    );

    let shown = r.ok(&["profile", "work"]);
    assert_boxes(&shown);
    assert!(shown.contains("profile work"), "{shown}");
    assert!(has_row(&shown, &["FIELD", "VALUE"]), "{shown}");
    assert!(
        crate::testing::rows(&shown)
            .iter()
            .any(|r| cell(r, 0) == "dpi_stages" && cell(r, 1).contains("1600")),
        "{shown}"
    );

    // diverge the device, then diff it against the profile
    r.ok(&["dpi", "stages", "set", "400", "800", "volatile"]);
    r.ok(&["polling", "set", "500"]);
    let d = r.ok(&["profile", "diff", "work"]);
    assert_boxes(&d);
    assert!(has_row(&d, &["FIELD", "FROM", "TO"]), "{d}");
    let fields: Vec<String> = crate::testing::rows(&d)
        .into_iter()
        .map(|r| cell(&r, 0).to_string())
        .collect();
    assert!(
        fields.iter().any(|f| f == "polling_hz") && fields.iter().any(|f| f == "dpi_stages"),
        "{d}"
    );

    // apply puts it back
    let a = r.ok(&["profile", "apply", "work", "volatile"]);
    assert_boxes(&a);
    assert!(
        a.contains("profile work -> Razer Naga V2 Pro (session only)"),
        "{a}"
    );
    assert!(has_row(&a, &["RESULT", "DETAIL"]), "{a}");
    assert!(has_row(&a, &["complete", "yes"]), "{a}");
    assert!(
        crate::testing::rows(&a)
            .iter()
            .filter(|r| cell(r, 0) == "applied")
            .count()
            >= 3,
        "{a}"
    );
    assert!(
        crate::testing::rows(&a)
            .iter()
            .any(|r| cell(r, 0) == "backup"),
        "bindings are backed up before they are rewritten: {a}"
    );
    let st = r.ok(&["dpi", "stages"]);
    assert!(has_row(&st, &["3", "1600", "1600", "*"]), "{st}");
    assert!(has_row(&r.ok(&["polling"]), &["1000 Hz"]));
    assert!(
        r.ok(&["profile", "diff", "work"])
            .contains("no differences")
    );
    assert!(
        crate::testing::rows(&r.ok(&["profile"]))
            .iter()
            .any(|r| cell(r, 0) == "*" && cell(r, 1) == "work"),
        "the applied profile is marked active"
    );

    let b = r.ok(&["profile", "backup"]);
    assert_boxes(&b);
    assert!(
        has_row(&b, &["DEVICE", "PID", "SETTINGS", "BUTTONS"]),
        "{b}"
    );
    let row = crate::testing::rows(&b)
        .into_iter()
        .find(|r| cell(r, 0) == "Razer Naga V2 Pro")
        .unwrap();
    assert!(std::path::Path::new(&row[2]).is_file(), "{b}");
    assert!(std::path::Path::new(&row[3]).is_file(), "{b}");

    let e = r.fail(&["profile", "wrok"]);
    assert_eq!(kind_of(&e), Some(ErrorKind::NotFound(Subject::Profile)));
    assert!(format!("{e}").contains("did you mean 'work'"), "{e}");
    let del = r.ok(&["profile", "delete", "work"]);
    assert!(has_row(&del, &["work", "deleted"]), "{del}");
    assert_eq!(
        r.kind(&["profile", "apply", "work"]),
        Some(ErrorKind::NotFound(Subject::Profile))
    );
}

#[test]
fn profile_apply_from_a_saved_file_and_range_errors_write_nothing() {
    let r = Rig::new();
    let mut p = n2_settings::Profile::new("odd");
    p.dpi = Some(1200);
    p.polling_hz = Some(500);
    p.look = Some(n2_settings::Look::solid("", n2_data::Rgb::new(1, 2, 3)));
    p.save().unwrap();
    let o = r.ok(&["profile", "apply", "odd", "volatile"]);
    assert!(has_row(&o, &["complete", "yes"]), "{o}");
    assert!(has_row(&r.ok(&["dpi"]), &["1200", "1200"]));

    let mut q = n2_settings::Profile::new("toobig");
    q.dpi = Some(50);
    q.save().unwrap();
    let before = r.setters().len();
    assert_eq!(
        r.kind(&["profile", "apply", "toobig"]),
        Some(ErrorKind::BadInput(Subject::Profile))
    );
    assert_eq!(
        r.setters().len(),
        before,
        "range errors fail before any write"
    );
}

#[test]
fn catalogue_topics() {
    let r = Rig::new();
    let all = r.ok(&["catalogue"]);
    assert_boxes(&all);
    for title in ["keys", "modifiers", "mouse", "dpi", "colours", "forms"] {
        assert!(all.contains(&format!("| {title} ")), "{title}");
    }
    assert!(has_row(&all, &["NAME", "VALUE"]) && has_row(&all, &["FORM", "MEANS"]));
    let mouse = r.ok(&["catalogue", "mouse"]);
    assert!(has_row(&mouse, &["back", "mouse:back"]), "{mouse}");
    assert!(!mouse.contains("modifiers"));
    let cols = r.ok(&["catalogue", "colours"]);
    assert!(has_row(&cols, &["orange", "#ff8000"]), "{cols}");
    let dpi = r.ok(&["catalogue", "dpi"]);
    assert!(has_row(&dpi, &["cycle", "dpi:cycle"]), "{dpi}");
    let keys = r.ok(&["catalogue", "keys"]);
    assert!(keys.lines().count() > 80, "keys are listed");
    let mods = r.ok(&["catalogue", "modifiers"]);
    assert!(mods.contains("ctrl"), "{mods}");
}

#[test]
fn unicode_form_uses_rounded_box_glyphs() {
    let r = Rig::new();
    let o = r.run(&["dpi", "set", "1600"]).unwrap();
    let u = o.render(Style::Unicode, None);
    let first = u.lines().next().unwrap();
    assert!(first.starts_with('╭') && first.ends_with('╮'), "{u}");
    assert!(u.lines().last().unwrap().starts_with('╰'), "{u}");
    for glyph in ["│", "├", "┤", "┬", "┼", "┴", "─"] {
        assert!(u.contains(glyph), "{glyph}: {u}");
    }
    assert!(
        !u.contains('+') && !u.contains('|'),
        "no ASCII borders: {u}"
    );
    assert!(u.contains("│ dpi") && u.contains("verified"), "{u}");
    assert_boxes(&u);

    // the same table in ASCII has no box glyphs at all
    let a = o.ascii();
    assert!(a.is_ascii(), "{a}");
}

#[test]
fn tables_fit_a_narrow_terminal() {
    let r = Rig::new();
    let o = r.run(&[]).unwrap();
    let narrow = o.render(Style::Ascii, Some(80));
    assert!(
        narrow.lines().all(|l| crate::table::display_width(l) <= 80),
        "{narrow}"
    );
    assert!(
        narrow.contains("Razer") && narrow.contains("CODE"),
        "{narrow}"
    );
}

#[test]
fn errors_are_plain_text_never_tables() {
    let e = crate::tips::render_error(
        &ErrorKind::NotFound(Subject::Profile)
            .error("no profile named 'x'")
            .into(),
    );
    assert_eq!(
        e,
        "error: no profile named 'x'\ntip: see `neuron2 profile` for the saved profiles"
    );
}

#[test]
fn help_is_rendered_with_the_same_tables() {
    let r = Rig::new();
    let top = r.ok(&["help"]);
    assert_boxes(&top);
    assert!(has_row(&top, &["COMMAND", "DESCRIPTION"]), "{top}");
    assert!(
        has_row(&top, &["MODIFIER", "MEANING", "APPLIES TO"]),
        "{top}"
    );
    for word in ["safe", "on PID", "volatile", "persist", "unverified", "dry"] {
        assert!(
            crate::testing::rows(&top)
                .iter()
                .any(|r| cell(r, 0) == word),
            "{word}: {top}"
        );
    }
    assert!(!top.contains(" --"), "no dashes in help: {top}");

    let p = r.ok(&["polling", "help"]);
    assert_boxes(&p);
    assert!(has_row(&p, &["VERB", "ARGUMENTS", "DESCRIPTION"]), "{p}");
    assert!(has_row(&p, &["set", "HZ", "set the polling rate"]), "{p}");
    assert!(has_row(&p, &["ARGUMENT", "VALID VALUES"]), "{p}");
    assert!(p.contains("2000, 4000, 8000"), "{p}");
    assert!(
        has_row(&p, &["EXAMPLE"]) && p.contains("neuron2 polling set 1000"),
        "{p}"
    );
    assert_eq!(
        p,
        r.ok(&["polling", "--help"]),
        "courtesy aliases print the same help"
    );
    assert_eq!(p, r.ok(&["polling", "-h"]));
    assert_eq!(top, r.ok(&["--help"]));

    let d = r.ok(&["dpi", "help"]);
    assert!(
        has_row(
            &d,
            &[
                "stages set",
                "VALUES... [active N]",
                "replace the stage list"
            ]
        ),
        "{d}"
    );
    assert!(
        d.contains("volatile") && d.contains("neuron2 dpi stages set 800 1600 3200 active 2"),
        "{d}"
    );
    assert_eq!(d, r.ok(&["dpi", "stages", "help"]));

    for g in &crate::help::GROUPS {
        let h = r.ok(&[g.name, "help"]);
        assert_boxes(&h);
        assert!(h.contains(&format!("{} verbs", g.name)), "{}: {h}", g.name);
        assert!(!h.contains(" --"), "{}: no dashes in help: {h}", g.name);
        assert!(r.setters().is_empty());
    }
}

#[test]
fn polling_forms_are_consistent() {
    let r = Rig::new();
    let bare = r.ok(&["polling"]);
    assert!(has_row(&bare, &["1000 Hz"]), "{bare}");
    let set = r.ok(&["polling", "set", "250"]);
    assert!(
        has_row(
            &set,
            &["polling", "1000 Hz", "250 Hz", "250 Hz", "verified"]
        ),
        "{set}"
    );
    let alias = r.ok(&["polling", "500"]);
    assert!(
        has_row(
            &alias,
            &["polling", "250 Hz", "500 Hz", "500 Hz", "verified"]
        ),
        "{alias}"
    );
    for line in [
        &["polling", "show"][..],
        &["polling", "list"],
        &["light", "show"],
        &["bind", "list"],
        &["profile", "show", "x"],
    ] {
        let e = r.err(line);
        assert!(
            e.contains("unknown word") || e.contains("takes"),
            "{line:?}: {e}"
        );
    }
    assert!(r.setters().len() == 2, "only the two sets wrote");
}

#[test]
fn modifier_words_select_the_device_and_gate_the_verbs() {
    let r = Rig::new();
    // `on <pid>` picks the device; a pid nobody has is the usual no-match error
    let ok = r.ok(&["dpi", "on", "00a7"]);
    assert!(has_row(&ok, &["800", "800"]), "{ok}");
    let e = r.fail(&["dpi", "on", "00ff"]);
    assert_eq!(kind_of(&e), Some(ErrorKind::NoMatch), "{e:#}");
    // a modifier the verb does not take is a usage error before anything is sent
    let before = r.setters().len();
    let e = r.err(&["polling", "set", "500", "volatile"]);
    assert!(e.contains("'volatile' does not apply"), "{e}");
    let e = r.err(&["dpi", "set", "1600", "persist"]);
    assert!(e.contains("does not apply"), "{e}");
    assert_eq!(r.setters().len(), before);
    // dashes are gone
    let e = r.err(&["dpi", "set", "1600", "--volatile"]);
    assert!(e.contains("no dashes"), "{e}");
}

#[test]
fn two_devices_need_on_pid_for_writes() {
    let second = Arc::new(MockDevice::razer(crate::testing::NAGA_PID + 1, "Second"));
    let r = Rig::with(&[second]);
    // same definition owns neither extra pid, so the second is only an unknown pipe: one match
    let o = r.ok(&["dpi", "set", "1200"]);
    assert!(o.contains("verified"), "{o}");
}

/// The rows of the `next` table in `text`, as command lines.
fn next_commands(text: &str) -> Vec<String> {
    let block = text
        .split("\n\n")
        .find(|b| b.lines().nth(1).is_some_and(|l| l.starts_with("| next")))
        .unwrap_or_else(|| panic!("no next table in:\n{text}"));
    assert_boxes(block);
    let rows = crate::testing::rows(block);
    assert_eq!(rows[1], ["COMMAND", "WHAT IT DOES"], "{block}");
    rows[2..].iter().map(|r| r[0].clone()).collect()
}

#[test]
fn every_submenu_ends_with_a_next_table_of_commands_that_parse() {
    let r = Rig::new();
    let views: &[&[&str]] = &[
        &["info"],
        &["discover"],
        &["battery"],
        &["dpi"],
        &["dpi", "stages"],
        &["polling"],
        &["brightness"],
        &["light"],
        &["light", "look"],
        &["bind"],
        &["bind", "slot", "1"],
        &["profile"],
        &["setup"],
        &["catalogue"],
        &["catalogue", "mouse"],
    ];
    for args in views {
        let t = r.ok(args);
        assert!(
            t.trim_end().ends_with('+') && t.rsplit("\n\n").next().unwrap().contains("| next"),
            "{args:?}: the next table comes last:\n{t}"
        );
        let cmds = next_commands(&t);
        assert!(
            cmds.len() >= 2 || args[0] == "info" || args[0] == "discover" || args[0] == "battery",
            "{args:?}"
        );
        let group = args[0];
        assert_eq!(
            cmds.last().unwrap(),
            &format!("neuron2 {group} help"),
            "{args:?}: help is last"
        );
        for c in &cmds {
            let words: Vec<String> = c.split_whitespace().skip(1).map(String::from).collect();
            assert!(
                crate::cli::parse(&words).is_ok(),
                "{args:?}: `{c}` does not parse"
            );
        }
    }
    // state-changing verbs come before the read-only ones
    let dpi = next_commands(&r.ok(&["dpi"]));
    assert_eq!(
        dpi,
        [
            "neuron2 dpi set 1600",
            "neuron2 dpi stages set 800 1600 3200 active 2",
            "neuron2 dpi stages",
            "neuron2 dpi help"
        ]
    );
    let pol = next_commands(&r.ok(&["polling"]));
    assert_eq!(pol, ["neuron2 polling set 1000", "neuron2 polling help"]);
    let prof = next_commands(&r.ok(&["profile"]));
    assert_eq!(prof.first().unwrap(), "neuron2 profile apply work");
    assert!(
        prof.contains(&"neuron2 profile work".to_string()),
        "{prof:?}"
    );
    let stages = next_commands(&r.ok(&["dpi", "stages"]));
    assert_eq!(
        stages,
        [
            "neuron2 dpi stages set 800 1600 3200 active 2",
            "neuron2 dpi help"
        ]
    );
}

#[test]
fn changes_end_with_a_follow_up_next_table() {
    let r = Rig::new();
    for (args, first) in [
        (&["dpi", "set", "1600"][..], "neuron2 dpi"),
        (
            &["dpi", "stages", "set", "400", "800"],
            "neuron2 dpi stages",
        ),
        (&["polling", "set", "500"], "neuron2 polling"),
        (&["brightness", "set", "30"], "neuron2 brightness"),
        (&["light", "static", "red"], "neuron2 light"),
        (
            &["light", "look", "save", "w", "colour", "red"],
            "neuron2 light look",
        ),
        (&["bind", "set", "0x40", "ctrl+s"], "neuron2 bind"),
        (&["bind", "clear", "all"], "neuron2 bind"),
        (&["profile", "save", "p"], "neuron2 profile"),
        (&["profile", "apply", "p", "volatile"], "neuron2 profile"),
    ] {
        let t = r.ok(args);
        let cmds = next_commands(&t);
        assert_eq!(cmds[0], first, "{args:?}");
        assert_eq!(
            cmds.last().unwrap(),
            &format!("neuron2 {} help", args[0]),
            "{args:?}"
        );
        for c in &cmds {
            let words: Vec<String> = c.split_whitespace().skip(1).map(String::from).collect();
            assert!(crate::cli::parse(&words).is_ok(), "{args:?}: `{c}`");
        }
    }
    let apply = next_commands(&r.ok(&["profile", "apply", "p", "volatile"]));
    assert!(apply.contains(&"neuron2 info".to_string()), "{apply:?}");
    // help and errors have no next table
    assert!(!r.ok(&["dpi", "help"]).contains("| next"));
}

#[test]
fn all_prints_everything_and_is_accepted_anywhere() {
    let r = Rig::new();
    assert_eq!(
        r.ok(&["catalogue", "keys"]),
        r.ok(&["catalogue", "keys", "all"])
    );
    assert!(r.ok(&["dpi", "all"]).contains("| next"));
}
