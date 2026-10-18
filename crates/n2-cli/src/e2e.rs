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
        "list",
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
fn list_info_and_discover() {
    let r = Rig::with(&[Arc::new(MockDevice::razer(0x1234, "Mystery Mouse"))]);
    let l = r.ok(&["list"]);
    assert_boxes(&l);
    assert!(has_row(&l, &["NAME", "CODENAME", "PID", "MODE"]), "{l}");
    assert!(
        has_row(&l, &["Razer Naga V2 Pro", "Aria", "00a7", "wired"]),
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
    let a = r.ok(&["adopt", "--dry-run"]);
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
        has_row(&s, &["neuron2 setup --adopt", "learn the new device"]),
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
    let o = r.ok(&["dpi", "1600"]);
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

    let v = r.ok(&["dpi", "800", "--y", "400", "--volatile"]);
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
    let o = r.ok(&["dpi", "stages", "400", "800", "1600", "--active", "2"]);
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
    let e = r.err(&["dpi", "stages", "400", "800", "--active", "3"]);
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
    let o = r.ok(&["polling", "500"]);
    assert_boxes(&o);
    assert!(
        has_row(&o, &["polling", "1000 Hz", "500 Hz", "500 Hz", "verified"]),
        "{o}"
    );
    let before = r.setters().len();
    assert_eq!(
        r.kind(&["polling", "750"]),
        Some(ErrorKind::BadInput(Subject::PollingRate))
    );
    assert_eq!(r.setters().len(), before);
}

#[test]
fn brightness_set_verifies_within_a_rounding_step() {
    let r = Rig::new();
    let o = r.ok(&["brightness", "40"]);
    assert_boxes(&o);
    assert!(o.contains("brightness (onboard)"), "{o}");
    assert!(
        has_row(&o, &["brightness", "50%", "40%", "40%", "verified"]),
        "{o}"
    );
    let planes: Vec<u8> = r.mock.args_sent(0x0f, 4).iter().map(|a| a[0]).collect();
    assert_eq!(planes, vec![0, 1]);
    let v = r.ok(&["brightness", "0", "--volatile"]);
    assert!(v.contains("brightness (session only)"), "{v}");
    assert!(has_row(&r.ok(&["brightness"]), &["0%"]));
}

#[test]
fn safe_mode_refuses_every_write_and_touches_nothing() {
    let r = Rig::new();
    n2_device::set_writes_paused(true);
    for args in [
        &["dpi", "1600"][..],
        &["dpi", "stages", "400", "800"],
        &["polling", "500"],
        &["brightness", "10"],
        &["light", "static", "red"],
        &["bind", "set", "0x40", "key:a"],
        &["bind", "clear", "0x40"],
    ] {
        let e = r.fail(args);
        assert_eq!(kind_of(&e), Some(ErrorKind::Paused), "{args:?}: {e:#}");
        let text = crate::tips::render_error(&e);
        assert_eq!(
            text,
            format!("error: {e:#}\ntip: drop --safe to let this command write to the device"),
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
    // reads still work
    assert!(has_row(&r.ok(&["dpi"]), &["800", "800"]));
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
    let v = r.ok(&["light", "static", "blue", "--volatile"]);
    assert!(has_row(&v, &["colour", "#0000ff", "applied"]), "{v}");
    assert!(
        has_row(&v, &["store", "session only", "session only"]),
        "{v}"
    );

    assert_eq!(
        r.kind(&["light", "static", "bluish"]),
        Some(ErrorKind::BadInput(Subject::Colour))
    );

    let empty = r.ok(&["light", "look", "list"]);
    assert!(has_row(&empty, &["no saved looks", "", ""]), "{empty}");
    let s = r.ok(&["light", "look", "save", "warm", "--colour", "ff8000"]);
    assert!(s.contains("saved look"), "{s}");
    assert!(has_row(&s, &["name", "warm"]), "{s}");
    assert!(has_row(&s, &["colour", "#ff8000"]), "{s}");
    let l = r.ok(&["light", "look", "list"]);
    assert!(has_row(&l, &["NAME", "COLOUR", "KEYS"]), "{l}");
    assert!(has_row(&l, &["warm", "#ff8000", "0"]), "{l}");
    let sh = r.ok(&["light", "look", "show", "warm"]);
    assert!(has_row(&sh, &["colour", "#ff8000"]), "{sh}");
    let a = r.ok(&["light", "look", "apply", "warm"]);
    assert!(has_row(&a, &["look", "warm", "applied"]), "{a}");
    let e = r.fail(&["light", "look", "apply", "warn"]);
    assert_eq!(kind_of(&e), Some(ErrorKind::NotFound(Subject::Look)));
    assert!(format!("{e}").contains("did you mean 'warm'"), "{e}");

    // a per-key look keeps its keys; the bare `light look` lists the looks
    r.ok(&[
        "light", "look", "save", "pair", "--key", "1=red", "--key", "0=green",
    ]);
    let k = r.ok(&["light", "look", "show", "pair"]);
    assert!(has_row(&k, &["LED", "COLOUR"]), "{k}");
    assert!(
        has_row(&k, &["0", "#00ff00"]) && has_row(&k, &["1", "#ff0000"]),
        "{k}"
    );
    assert!(has_row(&r.ok(&["light", "look"]), &["pair", "-", "2"]));

    let d = r.ok(&["light", "look", "delete", "warm"]);
    assert!(has_row(&d, &["warm", "deleted"]), "{d}");
    r.ok(&["light", "look", "delete", "pair"]);
    assert!(r.ok(&["light", "look", "list"]).contains("no saved looks"));
    assert_eq!(
        r.kind(&["light", "look", "save", "bad name", "--colour", "red"]),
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
    assert_eq!(o, r.ok(&["light", "show"]), "`light` is `light show`");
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
    let l = r.ok(&["bind", "list"]);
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
        &r.ok(&["bind", "list"]),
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
        &r.ok(&["bind", "list"]),
        &[b.as_str(), "1", "factory", "key:1"]
    ));

    r.ok(&["bind", "set", "0x40", "key:b"]);
    let all = r.ok(&["bind", "clear", "--all"]);
    assert!(all.contains("bind clear --all (live profile)"), "{all}");
    assert!(
        has_row(
            &all,
            &["button 64", "key:b", "factory (1)", "key:1", "verified"]
        ),
        "{all}"
    );
    let p = r.ok(&["bind", "list", "--slot", "1"]);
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
        Some("pass --allow-unverified to write it anyway")
    );
    assert_eq!(
        r.kind(&["bind", "set", "0x40", "key:nonsense"]),
        Some(ErrorKind::BadInput(Subject::Output)),
        "the output kind wins over the inner key error"
    );
    assert_eq!(r.setters().len(), before, "refusals write nothing");
    let p = r.ok(&["bind", "set", "0x40", "key:a", "--persist"]);
    assert!(p.contains("bind set (onboard, not hardware-proven)"), "{p}");
    let ok = r.ok(&["bind", "set", "0x40", "mouse:back", "--allow-unverified"]);
    assert!(
        has_row(
            &ok,
            &["button 64", "key:a", "mouse:back", "mouse:back", "verified"]
        ),
        "{ok}"
    );
}

#[test]
fn profile_save_apply_diff_backup_and_delete() {
    let r = Rig::new();
    let empty = r.ok(&["profile", "list"]);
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
        "dpi",
        "stages",
        "400",
        "800",
        "1600",
        "--active",
        "3",
        "--volatile",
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

    let list = r.ok(&["profile", "list"]);
    assert!(
        crate::testing::rows(&list)
            .iter()
            .any(|r| cell(r, 1) == "work" && cell(r, 2) == "session only"),
        "{list}"
    );

    let shown = r.ok(&["profile", "show", "work"]);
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
    r.ok(&["dpi", "stages", "400", "800", "--volatile"]);
    r.ok(&["polling", "500"]);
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
    let a = r.ok(&["profile", "apply", "work", "--volatile"]);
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
        crate::testing::rows(&r.ok(&["profile", "list"]))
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

    let e = r.fail(&["profile", "show", "wrok"]);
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
    let o = r.ok(&["profile", "apply", "odd", "--volatile"]);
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
    let o = r.run(&["dpi", "1600"]).unwrap();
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
    let widths: Vec<usize> = u.lines().map(crate::table::display_width).collect();
    assert!(widths.windows(2).all(|w| w[0] == w[1]), "{u}");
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
        narrow.contains("Razer") && narrow.contains("CONNECTION"),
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
        "error: no profile named 'x'\ntip: see `neuron2 profile list`"
    );
}
