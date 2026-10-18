//! End-to-end checks: real command-line text in, real `WriteGate` / `n2-profile` / `n2-bindings`
//! code in the middle, a phantom Naga on the bus at the far end.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use crate::testing::{BUTTON, TempDir, naga_def, naga_phantom, run_cmd};
use n2_data::{ErrorKind, Subject, kind_of};
use n2_device::Registry;
use n2_testkit::MockDevice;
use serde_json::json;
use std::sync::Arc;

/// Un-pause on drop, whatever a test does.
struct Unpause;
impl Drop for Unpause {
    fn drop(&mut self) {
        n2_device::set_writes_paused(false);
    }
}

struct Rig {
    reg: Registry,
    mock: Arc<MockDevice>,
    _tmp: TempDir,
    _pin: n2_fs::RunDirPin,
    _bus: n2_transport::BackendGuard,
    _lock: std::sync::MutexGuard<'static, ()>,
    _unpause: Unpause,
}

impl Rig {
    fn new() -> Rig {
        let lock = n2_testkit::lock();
        let tmp = TempDir::new("e2e");
        let pin = n2_fs::RunDirPin::to(tmp.path());
        let mock = Arc::new(naga_phantom());
        let bus = n2_testkit::bus(std::slice::from_ref(&mock));
        Rig {
            reg: Registry::from_defs(vec![naga_def()]),
            mock,
            _tmp: tmp,
            _pin: pin,
            _bus: bus,
            _lock: lock,
            _unpause: Unpause,
        }
    }

    fn run(&self, args: &[&str]) -> anyhow::Result<crate::out::Out> {
        run_cmd(&self.reg, args)
    }

    fn ok(&self, args: &[&str]) -> crate::out::Out {
        self.run(args).unwrap_or_else(|e| panic!("{args:?}: {e:#}"))
    }

    fn fail(&self, args: &[&str]) -> anyhow::Error {
        match self.run(args) {
            Ok(o) => panic!("{args:?} should fail, printed: {}", o.text),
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

#[test]
fn reads_report_the_phantom_state_in_both_shapes() {
    let r = Rig::new();
    let dpi = r.ok(&["dpi"]);
    assert_eq!(
        dpi.json,
        json!({ "x": 800, "y": 800, "requested": null, "verified": null })
    );
    assert_eq!(dpi.text, "DPI: 800 x 800");
    let hz = r.ok(&["polling"]);
    assert_eq!(hz.json, json!({ "hz": 1000 }));
    assert_eq!(r.ok(&["brightness"]).json["percent"], 50);
    assert_eq!(
        r.ok(&["battery"]).json,
        json!({ "percent": 80, "charging": false })
    );
    let st = r.ok(&["dpi", "stages"]);
    assert_eq!(st.json["stages"], json!([400, 800]));
    assert_eq!(
        (st.json["active_index"].clone(), st.json["active"].clone()),
        (json!(0), json!(1))
    );
    assert_eq!(
        st.text,
        "DPI stages: [400] 800  (active marked, 2 stage(s))"
    );
    assert!(r.setters().is_empty(), "reads never send a setter");
}

#[test]
fn dpi_set_writes_both_planes_and_verifies() {
    let r = Rig::new();
    let o = r.ok(&["dpi", "1600"]);
    assert_eq!(
        o.json,
        json!({ "x": 1600, "y": 1600, "requested": { "x": 1600, "y": 1600 }, "verified": true })
    );
    assert_eq!(o.text, "DPI -> 1600 x 1600  [verified]");
    let planes: Vec<u8> = r.mock.args_sent(4, 5).iter().map(|a| a[0]).collect();
    assert_eq!(planes, vec![0, 1], "volatile first, then onboard");
    assert_eq!(
        r.ok(&["dpi"]).json["x"],
        1600,
        "a plain read shows the live plane"
    );

    let v = r.ok(&["dpi", "800", "--y", "400", "--volatile"]);
    assert_eq!(
        (v.json["x"].clone(), v.json["y"].clone()),
        (json!(800), json!(400))
    );
    assert_eq!(
        r.mock.args_sent(4, 5).len(),
        3,
        "--volatile writes one plane"
    );
    assert_eq!(
        r.ok(&["dpi"]).json,
        json!({ "x": 800, "y": 400, "requested": null, "verified": null })
    );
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
    assert_eq!(o.json["stages"], json!([400, 800, 1600]));
    assert_eq!(o.json["active"], 2);
    assert_eq!(o.json["verified"], true);
    assert!(o.text.ends_with("[verified]"), "{}", o.text);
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
    assert_eq!(
        o.json,
        json!({ "hz": 500, "requested": 500, "verified": true })
    );
    assert_eq!(o.text, "polling -> 500 Hz  [verified]");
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
    assert_eq!(
        o.json,
        json!({ "percent": 40, "requested": 40, "verified": true })
    );
    assert_eq!(o.text, "brightness -> 40%  [verified]");
    let planes: Vec<u8> = r.mock.args_sent(0x0f, 4).iter().map(|a| a[0]).collect();
    assert_eq!(planes, vec![0, 1]);
    r.ok(&["brightness", "0", "--volatile"]);
    assert_eq!(r.ok(&["brightness"]).json["percent"], 0);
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
        assert_eq!(
            crate::tips::tip_for(&e),
            Some("drop --safe to let this command write to the device"),
            "{args:?}"
        );
    }
    assert!(
        r.setters().is_empty(),
        "nothing reached the device: {:?}",
        r.setters()
    );
    // reads still work
    assert_eq!(r.ok(&["dpi"]).json["x"], 800);
}

#[test]
fn light_static_and_looks() {
    let r = Rig::new();
    let o = r.ok(&["light", "static", "ff8000"]);
    assert_eq!(o.json["applied"]["colour"], "#ff8000");
    assert_eq!(
        o.json["persist"], true,
        "the matrix-era Naga can store a static colour"
    );
    let v = r.ok(&["light", "static", "blue", "--volatile"]);
    assert_eq!(
        (
            v.json["persist"].clone(),
            v.json["requested_persist"].clone()
        ),
        (json!(false), json!(false))
    );
    assert!(v.text.contains("session only"), "{}", v.text);

    assert_eq!(
        r.kind(&["light", "static", "bluish"]),
        Some(ErrorKind::BadInput(Subject::Colour))
    );

    let s = r.ok(&["light", "look", "save", "warm", "--colour", "ff8000"]);
    assert!(s.text.starts_with("saved look 'warm'"), "{}", s.text);
    assert_eq!(
        r.ok(&["light", "look", "list"]).json,
        json!({ "looks": ["warm"] })
    );
    assert_eq!(
        r.ok(&["light", "look", "show", "warm"]).json["colour"],
        "#ff8000"
    );
    let a = r.ok(&["light", "look", "apply", "warm"]);
    assert_eq!(a.json["applied"]["name"], "warm");
    let e = r.fail(&["light", "look", "apply", "warn"]);
    assert_eq!(kind_of(&e), Some(ErrorKind::NotFound(Subject::Look)));
    assert!(format!("{e}").contains("did you mean 'warm'"), "{e}");
    r.ok(&["light", "look", "delete", "warm"]);
    assert_eq!(r.ok(&["light", "look", "list"]).text, "no saved looks");
    assert_eq!(
        r.kind(&["light", "look", "save", "bad name", "--colour", "red"]),
        Some(ErrorKind::BadInput(Subject::Look))
    );
}

#[test]
fn light_show_describes_the_matrix() {
    let r = Rig::new();
    let o = r.ok(&["light"]);
    assert_eq!(o.json["protocol"], "matrix");
    assert_eq!(o.json["leds"], 2);
    assert!(o.text.contains("matrix lighting, 2 LEDs"), "{}", o.text);
    // the 1x2 Naga matrix is off the per-key layout, so a per-key map is refused before any write
    let before = r.setters().len();
    let e = r.err(&["light", "keys", "9=red"]);
    assert!(e.contains("custom-frame") || e.contains("off the"), "{e}");
    assert_eq!(r.setters().len(), before);
}

#[test]
fn bind_set_clear_and_list_round_trip() {
    let r = Rig::new();
    let l = r.ok(&["bind", "list"]);
    assert_eq!(l.json["buttons"][0]["id"], i64::from(BUTTON));
    assert_eq!(l.json["buttons"][0]["factory"], true);
    assert_eq!(l.json["buttons"][0]["bind"], "key:1");

    let s = r.ok(&["bind", "set", "0x40", "key:ctrl+s"]);
    assert_eq!(s.json["bind"], "key:ctrl+s");
    assert_eq!(s.json["verified"], true);
    assert_eq!(
        s.json["persist"], false,
        "buttons are written to the live profile unless --persist"
    );
    assert_eq!(s.text, "button 64 -> key:ctrl+s  [verified]");
    assert_eq!(
        r.ok(&["bind", "list"]).json["buttons"][0]["bind"],
        "key:ctrl+s"
    );
    assert_eq!(r.ok(&["bind", "list"]).json["buttons"][0]["factory"], false);

    let c = r.ok(&["bind", "clear", "64"]);
    assert_eq!(c.json["verified"], true);
    assert!(c.text.starts_with("button 64 -> factory (1)"), "{}", c.text);
    assert_eq!(r.ok(&["bind", "list"]).json["buttons"][0]["factory"], true);
    let all = r.ok(&["bind", "clear", "--all"]);
    assert_eq!(all.json["verified"], true);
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
    assert_eq!(p.json["persist"], true);
    let ok = r.ok(&["bind", "set", "0x40", "mouse:back", "--allow-unverified"]);
    assert_eq!(ok.json["verified"], true);
    assert_eq!(ok.json["bind"], "mouse:back");
}

#[test]
fn profile_save_apply_diff_backup_and_delete() {
    let r = Rig::new();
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
    assert_eq!(s.json["saved"], "work");
    assert!(
        s.json["summary"]
            .as_str()
            .unwrap()
            .contains("stages 400/800/1600"),
        "{}",
        s.json["summary"]
    );
    assert!(
        s.json["summary"].as_str().unwrap().contains("1 bind"),
        "{}",
        s.json["summary"]
    );

    let list = r.ok(&["profile", "list"]);
    assert_eq!(list.json["profiles"][0]["name"], "work");

    // diverge the device, then diff it against the profile
    r.ok(&["dpi", "stages", "400", "800", "--volatile"]);
    r.ok(&["polling", "500"]);
    let d = r.ok(&["profile", "diff", "work"]);
    assert_eq!(d.json["identical"], false);
    let fields: Vec<&str> = d.json["changes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["field"].as_str().unwrap())
        .collect();
    assert!(
        fields.contains(&"polling_hz") && fields.contains(&"dpi_stages"),
        "{fields:?}"
    );

    // apply puts it back
    let a = r.ok(&["profile", "apply", "work", "--volatile"]);
    assert_eq!(a.json["complete"], true, "{}", a.text);
    assert!(
        a.json["applied"].as_array().unwrap().len() >= 3,
        "{}",
        a.text
    );
    assert!(
        a.json["backup"].is_string(),
        "bindings are backed up before they are rewritten"
    );
    assert_eq!(
        r.ok(&["dpi", "stages"]).json["stages"],
        json!([400, 800, 1600])
    );
    assert_eq!(r.ok(&["polling"]).json["hz"], 1000);
    assert_eq!(r.ok(&["profile", "diff", "work"]).json["identical"], true);
    assert_eq!(r.ok(&["profile", "list"]).json["active"], "work");

    let b = r.ok(&["profile", "backup"]);
    let row = &b.json["backups"][0];
    assert!(std::path::Path::new(row["settings"].as_str().unwrap()).is_file());
    assert!(std::path::Path::new(row["buttons"].as_str().unwrap()).is_file());

    let e = r.fail(&["profile", "show", "wrok"]);
    assert_eq!(kind_of(&e), Some(ErrorKind::NotFound(Subject::Profile)));
    assert!(format!("{e}").contains("did you mean 'work'"), "{e}");
    r.ok(&["profile", "delete", "work"]);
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
    assert_eq!(o.json["complete"], true, "{}", o.text);
    assert_eq!(r.ok(&["dpi"]).json["x"], 1200);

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
fn json_errors_are_one_object() {
    let e = crate::tips::render_error(
        &ErrorKind::NotFound(Subject::Profile)
            .error("no profile named 'x'")
            .into(),
        true,
    );
    let v: serde_json::Value = serde_json::from_str(&e).unwrap();
    assert_eq!(v["error"], "no profile named 'x'");
    assert!(v["tip"].is_string());
}
