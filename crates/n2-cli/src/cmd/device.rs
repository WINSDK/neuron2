//! `list`, `info`, `discover`, `adopt`: which devices are there and what do they say about
//! themselves. Everything here is read-only except `adopt`, which writes plain config files.

use super::Ctx;
use crate::out::{Out, pid_hex};
use crate::{reading, session};
use anyhow::{Context, Result};
use n2_data::Capability;
use n2_device::synth::{self, SynthCtx};
use n2_device::{Device, RAZER_FEATURE_LEN, RAZER_VID};
use serde_json::{Value, json};
use std::fmt::Write as _;

pub fn list(ctx: &Ctx<'_>) -> Result<Out> {
    let found = session::connected(ctx.reg)?;
    let rows: Vec<Value> = found
        .iter()
        .map(|c| json!({ "name": c.def.name, "codename": c.def.codename, "pid": pid_hex(c.info.pid), "mode": c.mode_name().unwrap_or("?") }))
        .collect();
    let unknown = session::unknown(ctx.reg)?;
    let unknown_json: Vec<Value> = unknown
        .iter()
        .map(|(i, n)| json!({ "name": n, "pid": pid_hex(i.pid) }))
        .collect();
    let mut lines = Vec::new();
    if rows.is_empty() {
        lines.push("No recognized Razer devices found.".to_string());
    }
    for (i, n) in &unknown {
        lines.push(format!(
            "new device {n} (pid {}): run `neuron2 adopt` to learn it",
            pid_hex(i.pid)
        ));
    }
    for c in &found {
        lines.push(format!(
            "{}  [{}]  pid={}  mode={}",
            c.def.name,
            c.def.codename,
            pid_hex(c.info.pid),
            c.mode_name().unwrap_or("?")
        ));
    }
    Ok(Out::new(
        json!({ "devices": rows, "unknown": unknown_json }),
        lines.join("\n"),
    ))
}

pub fn info(ctx: &Ctx<'_>) -> Result<Out> {
    let (d, pos, total) = session::resolve_any(ctx.reg, ctx.pid)?;
    Ok(describe(&d, pos, total))
}

/// The `info` document for an open device. Each reading is attempted only when the definition
/// declares it, and one that fails is left out rather than failing the whole command.
#[must_use]
pub fn describe(d: &Device, pos: usize, total: usize) -> Out {
    let mut v = json!({ "name": d.def.name, "codename": d.def.codename, "pid": pid_hex(d.pid) });
    let mut lines = vec![
        format!("{} [{}]", d.def.name, d.def.codename),
        format!("  pid:      {}", pid_hex(d.pid)),
    ];
    if total > 1 {
        v["device"] = json!({ "index": pos, "of": total });
        let _ = write!(lines[0], "  ({pos} of {total} devices; --pid to pick)");
    }
    if d.def.has_command("firmware_version")
        && let Ok(fw) = reading::firmware(d)
    {
        lines.push(format!("  firmware: v{fw}"));
        v["firmware"] = fw.into();
    }
    if d.def.has_command("device_mode")
        && let Ok(m) = reading::device_mode(d)
    {
        v["mode"] = m.into();
        lines.push(format!("  mode:     0x{m:02x}"));
    }
    if d.def.supports(Capability::Dpi)
        && let Ok((x, y)) = reading::dpi(d)
    {
        v["dpi"] = json!({ "x": x, "y": y });
        lines.push(format!("  dpi:      {x} x {y}"));
    }
    if (d.def.supports(Capability::Polling) || d.def.supports(Capability::Polling2))
        && let Ok(hz) = reading::polling(d)
    {
        v["polling_hz"] = hz.into();
        lines.push(format!("  polling:  {hz} Hz"));
    }
    if d.def.supports(Capability::Brightness)
        && let Ok(b) = reading::brightness_percent(d)
    {
        v["brightness"] = b.into();
        lines.push(format!("  lighting: {b}% brightness"));
    }
    if d.def.supports(Capability::Battery)
        && let Ok((pct, charging)) = reading::battery(d)
    {
        v["battery"] = json!({ "percent": pct, "charging": charging });
        lines.push(format!(
            "  battery:  {pct}%{}",
            if charging { " (charging)" } else { "" }
        ));
    }
    let caps: Vec<&str> = d.def.capabilities().iter().map(|c| c.label()).collect();
    lines.push(format!(
        "  supports: {}",
        if caps.is_empty() {
            "nothing known".to_string()
        } else {
            caps.join(", ")
        }
    ));
    v["capabilities"] = json!(caps);
    Out::new(v, lines.join("\n"))
}

pub fn discover(ctx: &Ctx<'_>) -> Result<Out> {
    let infos = n2_transport::enumerate().context("enumerating HID devices")?;
    let mut rows = Vec::new();
    let mut lines = Vec::new();
    for i in infos.iter().filter(|i| i.vid == RAZER_VID) {
        let control = i.feature_len == RAZER_FEATURE_LEN;
        let def = ctx
            .reg
            .find_for_pipe(i)
            .or_else(|| ctx.reg.find_by_pid(i.vid, i.pid));
        rows.push(json!({
            "pid": pid_hex(i.pid),
            "product": i.product,
            "usage_page": i.usage_page,
            "usage": i.usage,
            "feature_len": i.feature_len,
            "control": control,
            "recognized": def.is_some(),
            "definition": def.map(|d| &d.name),
        }));
        let label: &str = if i.product.is_empty() {
            def.map_or("-", |d| d.name.as_str())
        } else {
            &i.product
        };
        lines.push(format!(
            "{}  usage {:04x}/{:04x}  feature {:>3}  {}  {}  {label}",
            pid_hex(i.pid),
            i.usage_page,
            i.usage,
            i.feature_len,
            if control { "control" } else { "       " },
            if def.is_some() { "known  " } else { "unknown" },
        ));
    }
    if rows.is_empty() {
        lines.push("No Razer HID interfaces found.".to_string());
    }
    Ok(Out::new(json!({ "interfaces": rows }), lines.join("\n")))
}

pub fn adopt(ctx: &Ctx<'_>, dry_run: bool) -> Result<Out> {
    if dry_run {
        return adopt_preview(ctx);
    }
    let a = synth::adopt_unknown(ctx.reg)?;
    let mut lines: Vec<String> = a.skipped.iter().map(|s| format!("skipped {s}")).collect();
    if a.adopted.is_empty() && a.skipped.is_empty() {
        lines.push("nothing to adopt: every connected device is already known.".to_string());
    }
    for d in &a.adopted {
        lines.push(format!(
            "adopted {} (pid {}) -> {}",
            d.name,
            pid_hex(d.pid),
            d.path.display()
        ));
        lines.push("  it is plain config now (devices/auto/): edit to refine; a curated devices/*.toml shadows it.".to_string());
    }
    let adopted: Vec<Value> =
        a.adopted.iter().map(|d| json!({ "pid": pid_hex(d.pid), "name": d.name, "path": d.path.display().to_string() })).collect();
    Ok(Out::new(
        json!({ "adopted": adopted, "skipped": a.skipped, "dry_run": false }),
        lines.join("\n"),
    ))
}

/// What adoption would write, without writing: probe each unknown pipe and print the definition.
fn adopt_preview(ctx: &Ctx<'_>) -> Result<Out> {
    let unknown = session::unknown(ctx.reg)?;
    let mut lines = Vec::new();
    let mut docs = Vec::new();
    for (info, _) in &unknown {
        let Ok(t) = n2_transport::open_path(&info.path) else {
            continue;
        };
        let Some(s) = synth::synthesize(&*t, &SynthCtx::from_info(info)) else {
            continue;
        };
        let text = synth::emit_toml(&s);
        lines.push(format!(
            "# pid {} - round trip ~{} ms - would write {}\n{text}",
            pid_hex(info.pid),
            s.roundtrip_ms,
            synth::auto_def_path(info.pid).display()
        ));
        docs.push(json!({ "pid": pid_hex(info.pid), "name": s.def.name, "path": synth::auto_def_path(info.pid).display().to_string(), "toml": text }));
    }
    if docs.is_empty() {
        lines.push("nothing to adopt: no unknown device answered.".to_string());
    }
    Ok(Out::new(
        json!({ "adopted": docs, "skipped": [], "dry_run": true }),
        lines.join("\n"),
    ))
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

        let l = list(&ctx).unwrap();
        assert_eq!(l.json["devices"][0]["name"], "Razer Naga V2 Pro");
        assert_eq!(l.json["devices"][0]["pid"], "00a7");
        assert_eq!(l.json["devices"][0]["mode"], "wired");
        assert_eq!(l.json["unknown"][0]["pid"], "1234");
        assert!(
            l.text
                .contains("new device Mystery Mouse (pid 1234): run `neuron2 adopt`"),
            "{}",
            l.text
        );
        assert!(
            l.text
                .contains("Razer Naga V2 Pro  [Aria]  pid=00a7  mode=wired"),
            "{}",
            l.text
        );

        let d = discover(&ctx).unwrap();
        assert_eq!(d.json["interfaces"].as_array().unwrap().len(), 2);
        assert_eq!(d.json["interfaces"][0]["recognized"], true);
        assert_eq!(d.json["interfaces"][1]["recognized"], false);
        assert!(d.text.contains("unknown"), "{}", d.text);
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
        .unwrap();
        assert_eq!(o.json["firmware"], "1.02");
        assert_eq!(o.json["dpi"], json!({ "x": 800, "y": 800 }));
        assert_eq!(o.json["polling_hz"], 1000);
        assert_eq!(o.json["brightness"], 50);
        assert_eq!(
            o.json["battery"],
            json!({ "percent": 80, "charging": false })
        );
        assert!(
            o.text.contains("firmware: v1.02") && o.text.contains("battery:  80%"),
            "{}",
            o.text
        );
        assert!(o.json.get("device").is_none(), "one device: no index");
    }

    #[test]
    fn adopt_with_nothing_unknown_says_so() {
        let _l = n2_testkit::lock();
        let reg = Registry::from_defs(vec![naga_def()]);
        let _g = n2_testkit::bus(&[Arc::new(naga_phantom())]);
        let o = adopt(
            &Ctx {
                reg: &reg,
                pid: None,
            },
            false,
        )
        .unwrap();
        assert!(o.text.contains("nothing to adopt"), "{}", o.text);
        let o = adopt(
            &Ctx {
                reg: &reg,
                pid: None,
            },
            true,
        )
        .unwrap();
        assert_eq!(o.json["dry_run"], true);
    }
}
