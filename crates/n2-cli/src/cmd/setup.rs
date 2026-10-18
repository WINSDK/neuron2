//! `setup`: prepare first use. Creates the data directories, lists the hardware, checks that each
//! recognised device can be opened, and (with `--adopt`) learns unknown ones.

use super::{Ctx, device};
use crate::out::{Out, pid_hex};
use crate::session;
use anyhow::{Context, Result};
use serde_json::{Value, json};
use std::path::PathBuf;

fn data_dirs() -> Vec<(&'static str, PathBuf)> {
    use n2_fs::paths;
    vec![
        ("profiles", paths::profiles_dir()),
        ("looks", paths::looks_dir()),
        ("devices", paths::devices_dir()),
        ("devices/auto", paths::devices_auto_dir()),
        ("backups", paths::backups_dir()),
    ]
}

pub fn run(ctx: &Ctx<'_>, adopt: bool) -> Result<Out> {
    let root = n2_fs::run_root();
    let mut lines = vec![format!("data directory: {}", root.display())];
    let mut dirs = Vec::new();
    for (label, path) in data_dirs() {
        n2_fs::paths::ensure_dir(&path).with_context(|| format!("creating {}", path.display()))?;
        dirs.push(json!({ "name": label, "path": path.display().to_string() }));
    }
    lines.push(format!(
        "  ready: {}",
        data_dirs()
            .iter()
            .map(|(l, _)| *l)
            .collect::<Vec<_>>()
            .join(", ")
    ));

    let mut devices = Vec::new();
    let found = session::connected(ctx.reg)?;
    if found.is_empty() {
        lines.push("no recognized Razer devices connected".to_string());
    }
    for c in &found {
        let opened = c.open();
        let (status, err): (&str, Option<String>) = match &opened {
            Ok(_) => ("ok", None),
            Err(e) => ("cannot open", Some(format!("{e:#}"))),
        };
        lines.push(format!(
            "{} (pid {}, {}): {status}",
            c.def.name,
            pid_hex(c.info.pid),
            c.mode_name().unwrap_or("?")
        ));
        if let Some(e) = &err {
            lines.push(format!("  {e}"));
            if cfg!(target_os = "linux") {
                lines.push("  tip: grant your user read/write on /dev/hidraw* with a udev rule (docs/CLI.md, Linux access)".to_string());
            } else {
                lines.push("  tip: close other tools holding the device (Synapse, other HID software) and retry".to_string());
            }
        }
        devices.push(json!({ "name": c.def.name, "pid": pid_hex(c.info.pid), "mode": c.mode_name(), "openable": err.is_none(), "error": err }));
    }

    let unknown = session::unknown(ctx.reg)?;
    let unknown_json: Vec<Value> = unknown
        .iter()
        .map(|(i, n)| json!({ "name": n, "pid": pid_hex(i.pid) }))
        .collect();
    let mut adopted = Value::Null;
    if !unknown.is_empty() {
        if adopt {
            let o = device::adopt(ctx, false)?;
            lines.push(o.text);
            adopted = o.json;
        } else {
            for (i, n) in &unknown {
                lines.push(format!("new device {n} (pid {}): run `neuron2 setup --adopt` or `neuron2 adopt` to learn it", pid_hex(i.pid)));
            }
        }
    }
    lines.push("next: `neuron2 info`, `neuron2 dpi`, `neuron2 profile save <name>`".to_string());
    Ok(Out::new(
        json!({ "data_dir": root.display().to_string(), "directories": dirs, "devices": devices, "unknown": unknown_json, "adopted": adopted }),
        lines.join("\n"),
    ))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::testing::{TempDir, naga_def, naga_phantom};
    use n2_device::Registry;
    use n2_testkit::MockDevice;
    use std::sync::Arc;

    #[test]
    fn setup_creates_directories_and_reports_hardware() {
        let _l = n2_testkit::lock();
        let tmp = TempDir::new("setup");
        let _pin = n2_fs::RunDirPin::to(tmp.path());
        let reg = Registry::from_defs(vec![naga_def()]);
        let _g = n2_testkit::bus(&[
            Arc::new(naga_phantom()),
            Arc::new(MockDevice::razer(0x1234, "Mystery Mouse")),
        ]);
        let o = run(
            &Ctx {
                reg: &reg,
                pid: None,
            },
            false,
        )
        .unwrap();
        for d in ["profiles", "looks", "devices", "backups"] {
            assert!(tmp.path().join(d).is_dir(), "{d}");
        }
        assert!(tmp.path().join("devices").join("auto").is_dir());
        assert_eq!(o.json["devices"][0]["openable"], true);
        assert_eq!(o.json["unknown"][0]["pid"], "1234");
        assert!(
            o.text.contains("Razer Naga V2 Pro (pid 00a7, wired): ok"),
            "{}",
            o.text
        );
        assert!(o.text.contains("setup --adopt"), "{}", o.text);
    }
}
