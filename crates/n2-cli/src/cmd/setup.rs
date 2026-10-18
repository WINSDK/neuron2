//! `setup`: prepare first use. Creates the data directories, lists the hardware, checks that each
//! recognised device can be opened, and (with `--adopt`) learns unknown ones.

use crate::cmd::{Ctx, device};
use crate::out::{Out, pid_hex};
use crate::table::Table;
use anyhow::{Context, Result};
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
    let mut dirs =
        Table::new(&["DIRECTORY", "PATH"]).title(format!("data directory {}", root.display()));
    for (label, path) in data_dirs() {
        n2_fs::paths::ensure_dir(&path).with_context(|| format!("creating {}", path.display()))?;
        dirs.push([label.to_string(), path.display().to_string()]);
    }
    let mut out = Out::one(dirs);

    let found = ctx.reg.connected()?;
    let mut devices = Table::new(&["NAME", "PID", "MODE", "ACCESS"])
        .title("devices")
        .when_empty("no recognized Razer devices connected");
    let mut problems = Vec::new();
    for c in &found {
        let access = match c.open() {
            Ok(_) => "ok".to_string(),
            Err(e) => {
                problems.push(format!("{}: {e:#}", c.def.name));
                "cannot open".to_string()
            }
        };
        devices.push([
            c.def.name.clone(),
            pid_hex(c.info.pid),
            c.mode_name().unwrap_or("?").to_string(),
            access,
        ]);
    }
    out.push(devices);
    if !problems.is_empty() {
        problems.push(if cfg!(target_os = "linux") {
            "tip: grant your user read/write on /dev/hidraw* with a udev rule (docs/CLI.md, Linux access)".to_string()
        } else {
            "tip: close other tools holding the device (Synapse, other HID software) and retry".to_string()
        });
        out.notes("access problems", &problems);
    }

    let unknown = ctx.reg.unknown()?;
    if !unknown.is_empty() {
        if adopt {
            out.extend(device::adopt(ctx, false)?);
        } else {
            out.push(device::unknown_table(&unknown));
        }
    }
    let mut next = Table::new(&["COMMAND", "DOES"]).title("next");
    next.push(["neuron2 info", "show a device's settings"]);
    next.push(["neuron2 dpi", "read or set the DPI"]);
    next.push([
        "neuron2 profile save <name>",
        "capture the device's settings",
    ]);
    if !unknown.is_empty() && !adopt {
        next.push(["neuron2 setup --adopt", "learn the new device"]);
    }
    out.push(next);
    Ok(out)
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
        let o = o.ascii();
        assert!(
            o.contains("| Razer Naga V2 Pro | 00a7 | wired | ok     |"),
            "{o}"
        );
        assert!(o.contains("| Mystery Mouse | 1234 |"), "{o}");
        assert!(o.contains("neuron2 setup --adopt"), "{o}");
    }
}
