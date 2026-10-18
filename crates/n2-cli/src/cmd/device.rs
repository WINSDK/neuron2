//! `list`, `info`, `discover`, `adopt`: which devices are there and what do they say about
//! themselves. Everything here is read-only except `adopt`, which writes plain config files.

use crate::cmd::Ctx;
use crate::out::{Out, pid_hex};
use crate::table::{NO, Table, YES};
use anyhow::{Context, Result};
use n2_data::{Capability, DeviceDef};
use n2_device::read;
use n2_device::synth::{self, SynthCtx};
use n2_device::{Device, RAZER_VID, is_razer_control_pipe};

pub fn list(ctx: &Ctx<'_>) -> Result<Out> {
    let found = ctx.reg.connected()?;
    let unknown = ctx.reg.unknown()?;
    let mut devices = Table::new(&["NAME", "CODENAME", "PID", "MODE"])
        .title("devices")
        .when_empty("No recognized Razer devices found.");
    for c in &found {
        devices.push([
            c.def.name.clone(),
            c.def.codename.clone(),
            pid_hex(c.info.pid),
            c.mode_name().unwrap_or("?").to_string(),
        ]);
    }
    let mut out = Out::one(devices);
    if !unknown.is_empty() {
        out.push(unknown_table(&unknown));
    }
    Ok(out)
}

/// Unrecognized Razer control pipes, with the command that learns them.
pub fn unknown_table(unknown: &[(n2_transport::HidDeviceInfo, String)]) -> Table {
    let mut t = Table::new(&["NAME", "PID", "NEXT"]).title("new devices");
    for (i, n) in unknown {
        t.push([
            n.clone(),
            pid_hex(i.pid),
            "run `neuron2 adopt` to learn it".to_string(),
        ]);
    }
    t
}

pub fn info(ctx: &Ctx<'_>) -> Result<Out> {
    let (d, pos, total) = ctx.reg.resolve_any(ctx.pid)?;
    Ok(describe(&d, pos, total))
}

/// The `info` table for an open device. Each reading is attempted only when the definition
/// declares it, and one that fails is left out rather than failing the whole command.
#[must_use]
pub fn describe(d: &Device, pos: usize, total: usize) -> Out {
    let mut t = Table::fields(format!("{} [{}]", d.def.name, d.def.codename));
    t.push(["pid".to_string(), pid_hex(d.pid)]);
    if total > 1 {
        t.push([
            "device".to_string(),
            format!("{pos} of {total} (--pid to pick)"),
        ]);
    }
    if d.def.has_command("firmware_version")
        && let Ok(fw) = read::firmware(d)
    {
        t.push(["firmware".to_string(), format!("v{fw}")]);
    }
    if d.def.has_command("device_mode")
        && let Ok(m) = read::device_mode(d)
    {
        t.push(["mode".to_string(), format!("0x{m:02x}")]);
    }
    if d.def.supports(Capability::Dpi)
        && let Ok((x, y)) = read::dpi(d)
    {
        t.push(["dpi".to_string(), format!("{x} x {y}")]);
    }
    if (d.def.supports(Capability::Polling) || d.def.supports(Capability::Polling2))
        && let Ok(hz) = read::polling_rate(d)
    {
        t.push(["polling".to_string(), format!("{hz} Hz")]);
    }
    if d.def.supports(Capability::Brightness)
        && let Ok(b) = read::brightness_percent(d)
    {
        t.push(["brightness".to_string(), format!("{b}%")]);
    }
    if d.def.supports(Capability::Battery)
        && let Ok((pct, charging)) = read::battery(d)
    {
        t.push([
            "battery".to_string(),
            format!("{pct}%{}", if charging { " (charging)" } else { "" }),
        ]);
    }
    Out::one(t).with(capability_table(&d.def))
}

/// Capabilities grouped by name: one row each, with ticks for what can be read and what can be set.
/// Lighting is write-only, onboard storage is the target of the set side, and a button function
/// capability covers both directions.
fn capability_table(def: &DeviceDef) -> Table {
    use Capability as C;
    let rows: [(&str, Option<C>, Option<C>); 9] = [
        ("DPI", Some(C::Dpi), Some(C::SetDpi)),
        ("DPI stages", Some(C::DpiStages), Some(C::SetDpiStages)),
        ("Polling rate", Some(C::Polling), Some(C::SetPolling)),
        ("Hi-res polling", Some(C::Polling2), Some(C::SetPolling2)),
        ("Brightness", Some(C::Brightness), Some(C::SetBrightness)),
        ("Battery (read only)", Some(C::Battery), None),
        ("Onboard storage", None, Some(C::Storage)),
        ("Lighting", None, Some(C::Lighting)),
        (
            "Button functions",
            Some(C::ButtonFunction),
            Some(C::ButtonFunction),
        ),
    ];
    let mark = |c: Option<C>| match c {
        Some(c) if def.supports(c) => YES,
        _ => NO,
    };
    let mut t = Table::new(&["CAPABILITY", "READ", "SET"]).title("capabilities");
    for (name, read, set) in rows {
        t.push([name, mark(read), mark(set)]);
    }
    t
}

pub fn discover(ctx: &Ctx<'_>) -> Result<Out> {
    let infos = n2_transport::enumerate().context("enumerating HID devices")?;
    let mut t = Table::new(&[
        "PID",
        "PRODUCT",
        "USAGE",
        "FEATURE",
        "CONTROL",
        "DEFINITION",
    ])
    .title("Razer HID interfaces")
    .right(3)
    .when_empty("No Razer HID interfaces found.");
    for i in infos.iter().filter(|i| i.vid == RAZER_VID) {
        let control = is_razer_control_pipe(i);
        let def = ctx
            .reg
            .find_for_pipe(i)
            .or_else(|| ctx.reg.find_by_pid(i.vid, i.pid));
        t.push([
            pid_hex(i.pid),
            if i.product.is_empty() {
                "-".to_string()
            } else {
                i.product.clone()
            },
            format!("{:04x}/{:04x}", i.usage_page, i.usage),
            i.feature_len.to_string(),
            if control { "yes" } else { "no" }.to_string(),
            def.map_or_else(|| "unknown".to_string(), |d| d.name.clone()),
        ]);
    }
    Ok(Out::one(t))
}

pub fn adopt(ctx: &Ctx<'_>, dry_run: bool) -> Result<Out> {
    if dry_run {
        return adopt_preview(ctx);
    }
    let a = synth::adopt_unknown(ctx.reg)?;
    let mut t = Table::new(&["RESULT", "PID", "NAME", "DETAIL"])
        .title("adopt")
        .when_empty("nothing to adopt: every connected device is already known.");
    for s in &a.skipped {
        t.push([
            "skipped".to_string(),
            String::new(),
            String::new(),
            s.clone(),
        ]);
    }
    for d in &a.adopted {
        t.push([
            "adopted".to_string(),
            pid_hex(d.pid),
            d.name.clone(),
            d.path.display().to_string(),
        ]);
    }
    let mut out = Out::one(t);
    if !a.adopted.is_empty() {
        out.notes(
            "adopted devices",
            &["it is plain config now (devices/auto/): edit to refine; a curated devices/*.toml shadows it.".to_string()],
        );
    }
    Ok(out)
}

/// What adoption would write, without writing: probe each unknown pipe and show the definition.
fn adopt_preview(ctx: &Ctx<'_>) -> Result<Out> {
    let unknown = ctx.reg.unknown()?;
    let mut summary = Table::new(&["PID", "NAME", "ROUND TRIP", "WOULD WRITE"])
        .title("adopt (dry run)")
        .right(2)
        .when_empty("nothing to adopt: no unknown device answered.");
    let mut docs = Vec::new();
    for (info, _) in &unknown {
        let Ok(t) = n2_transport::open_path(&info.path) else {
            continue;
        };
        let Some(s) = synth::synthesize(&*t, &SynthCtx::from_info(info)) else {
            continue;
        };
        summary.push([
            pid_hex(info.pid),
            s.def.name.clone(),
            format!("~{} ms", s.roundtrip_ms),
            synth::auto_def_path(info.pid).display().to_string(),
        ]);
        docs.push(Table::lines(
            format!("definition for pid {}", pid_hex(info.pid)),
            "TOML",
            synth::emit_toml(&s).trim_end(),
        ));
    }
    let mut out = Out::one(summary);
    for d in docs {
        out.push(d);
    }
    Ok(out)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::testing::{naga_def, naga_phantom};
    use n2_device::Registry;
    use n2_testkit::MockDevice;
    use std::sync::Arc;

    #[test]
    fn list_and_discover_over_the_phantom_bus() {
        let _l = n2_testkit::lock();
        let reg = Registry::from_defs(vec![naga_def()]);
        let _g = n2_testkit::bus(&[
            Arc::new(naga_phantom()),
            Arc::new(MockDevice::razer(0x1234, "Mystery Mouse")),
        ]);
        let ctx = Ctx {
            reg: &reg,
            pid: None,
        };

        let l = list(&ctx).unwrap().ascii();
        assert!(
            l.contains("| Razer Naga V2 Pro | Aria     | 00a7 | wired |"),
            "{l}"
        );
        assert!(
            l.contains("| Mystery Mouse | 1234 | run `neuron2 adopt` to learn it"),
            "{l}"
        );

        let d = discover(&ctx).unwrap().ascii();
        assert!(d.contains("| PID  | PRODUCT"), "{d}");
        assert!(d.contains("| 00a7 |") && d.contains("| 1234 |"), "{d}");
        assert!(
            d.contains("unknown") && d.contains("Razer Naga V2 Pro"),
            "{d}"
        );
    }

    #[test]
    fn info_reads_what_the_definition_declares() {
        let _l = n2_testkit::lock();
        let reg = Registry::from_defs(vec![naga_def()]);
        let _g = n2_testkit::bus(&[Arc::new(naga_phantom())]);
        let o = info(&Ctx {
            reg: &reg,
            pid: None,
        })
        .unwrap()
        .ascii();
        for want in [
            "| firmware   | v1.02",
            "| dpi        | 800 x 800",
            "| polling    | 1000 Hz",
            "| brightness | 50%",
            "| battery    | 80%",
        ] {
            assert!(o.contains(want), "{want}: {o}");
        }
        assert!(!o.contains("| device "), "one device: no index: {o}");
    }

    #[test]
    fn adopt_with_nothing_unknown_says_so() {
        let _l = n2_testkit::lock();
        let reg = Registry::from_defs(vec![naga_def()]);
        let _g = n2_testkit::bus(&[Arc::new(naga_phantom())]);
        let ctx = Ctx {
            reg: &reg,
            pid: None,
        };
        let o = adopt(&ctx, false).unwrap().ascii();
        assert!(o.contains("nothing to adopt"), "{o}");
        let o = adopt(&ctx, true).unwrap().ascii();
        assert!(o.contains("adopt (dry run)"), "{o}");
    }
}
