//! `dpi`: the active sensitivity, and the stage list the DPI button cycles through.

use super::{Ctx, store_for, verdict};
use crate::cli::{DpiArgs, DpiCmd};
use crate::out::Out;
use crate::reading;
use crate::session::{self, Intent, Need};
use anyhow::{Result, bail};
use n2_data::{Capability, DpiStage, Store};
use n2_writes::WriteGate;
use serde_json::json;

/// Most stages the firmware table holds.
pub const MAX_STAGES: usize = 5;

pub fn run(ctx: &Ctx<'_>, args: DpiArgs) -> Result<Out> {
    match args.action {
        Some(DpiCmd::Stages {
            values,
            active,
            volatile,
        }) => stages(ctx, &values, active, volatile),
        None => active(ctx, args.value, args.y, args.volatile),
    }
}

fn active(ctx: &Ctx<'_>, value: Option<u16>, y: Option<u16>, volatile: bool) -> Result<Out> {
    let Some(x) = value else {
        if y.is_some() {
            bail!("--y needs a horizontal DPI value too: `neuron2 dpi 1600 --y 800`");
        }
        let d = session::resolve(ctx.reg, ctx.pid, Need::Cap(Capability::Dpi), Intent::Read)?;
        let (x, y) = reading::dpi(&d)?;
        return Ok(Out::new(
            json!({ "x": x, "y": y, "requested": null, "verified": null }),
            format!("DPI: {x} x {y}"),
        ));
    };
    let y = y.unwrap_or(x);
    let d = session::resolve(
        ctx.reg,
        ctx.pid,
        Need::Cap(Capability::SetDpi),
        Intent::Write,
    )?;
    let gate = WriteGate::new(&d)?;
    let store = store_for(volatile);
    gate.set_dpi(x, y, store)?;
    let (gx, gy) = reading::dpi_in(&d, store)?;
    let ok = (gx, gy) == (x, y);
    Ok(Out::new(
        json!({ "x": gx, "y": gy, "requested": { "x": x, "y": y }, "verified": ok }),
        format!("DPI -> {gx} x {gy}  [{}]", verdict(ok)),
    ))
}

/// `--active` is 1-based; reject a stage that is not in the list instead of clamping.
pub fn validate_active(active: u8, count: usize) -> Result<()> {
    if active < 1 || usize::from(active) > count {
        bail!(
            "--active {active} is out of range: there {} only {count} stage{} (use 1..={count})",
            if count == 1 { "is" } else { "are" },
            if count == 1 { "" } else { "s" }
        );
    }
    Ok(())
}

fn stage_text(st: &[DpiStage], active: Option<u8>) -> String {
    if st.is_empty() {
        return "DPI stages: (none reported)".to_string();
    }
    let list: Vec<String> = st
        .iter()
        .enumerate()
        .map(|(i, s)| {
            let v = if s.x == s.y {
                s.x.to_string()
            } else {
                format!("{}x{}", s.x, s.y)
            };
            if Some(i as u8) == active {
                format!("[{v}]")
            } else {
                v
            }
        })
        .collect();
    format!(
        "DPI stages: {}  (active marked, {} stage(s))",
        list.join(" "),
        st.len()
    )
}

fn stage_json(st: &[DpiStage], active: Option<u8>) -> serde_json::Value {
    let act = active.unwrap_or(0);
    json!({
        "stages": st.iter().map(|s| s.x).collect::<Vec<_>>(),
        "stages_xy": st.iter().map(|s| json!({ "x": s.x, "y": s.y })).collect::<Vec<_>>(),
        "active_index": act,
        "active": u16::from(act) + 1,
    })
}

fn stages(ctx: &Ctx<'_>, values: &[u16], active: u8, volatile: bool) -> Result<Out> {
    if values.is_empty() {
        let d = session::resolve(
            ctx.reg,
            ctx.pid,
            Need::AnyOf(&[Capability::DpiStages]),
            Intent::Read,
        )?;
        let t = reading::stages(&d, Store::Volatile)?;
        return Ok(Out::new(
            stage_json(&t.stages, t.active),
            stage_text(&t.stages, t.active),
        ));
    }
    if values.len() > MAX_STAGES {
        bail!(
            "dpi stages need 1 to {MAX_STAGES} values, got {}",
            values.len()
        );
    }
    validate_active(active, values.len())?;
    let want: Vec<DpiStage> = values.iter().map(|&v| DpiStage::symmetric(v)).collect();
    let d = session::resolve(
        ctx.reg,
        ctx.pid,
        Need::Cap(Capability::SetDpiStages),
        Intent::Write,
    )?;
    let gate = WriteGate::new(&d)?;
    gate.set_dpi_stages(&want, active - 1, store_for(volatile))?;
    let t = reading::stages(&d, store_for(volatile))?;
    let ok = t.stages == want && t.active == Some(active - 1);
    let mut j = stage_json(&t.stages, t.active);
    j["requested"] = json!(values);
    j["verified"] = json!(ok);
    Ok(Out::new(
        j,
        format!("{}  [{}]", stage_text(&t.stages, t.active), verdict(ok)),
    ))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn active_must_be_in_the_list() {
        assert!(validate_active(1, 1).is_ok());
        assert!(validate_active(3, 3).is_ok());
        let e = validate_active(9, 2).unwrap_err().to_string();
        assert!(e.contains("out of range") && e.contains("1..=2"), "{e}");
        assert!(validate_active(0, 2).is_err());
        assert!(
            validate_active(2, 1)
                .unwrap_err()
                .to_string()
                .contains("there is only 1 stage ")
        );
    }

    #[test]
    fn stage_rendering() {
        let st = [
            DpiStage::symmetric(400),
            DpiStage { x: 800, y: 500 },
            DpiStage::symmetric(1600),
        ];
        assert_eq!(
            stage_text(&st, Some(1)),
            "DPI stages: 400 [800x500] 1600  (active marked, 3 stage(s))"
        );
        assert_eq!(stage_text(&[], None), "DPI stages: (none reported)");
        let j = stage_json(&st, Some(2));
        assert_eq!(j["stages"], json!([400, 800, 1600]));
        assert_eq!(
            (j["active_index"].clone(), j["active"].clone()),
            (json!(2), json!(3))
        );
        assert_eq!(j["stages_xy"][1], json!({ "x": 800, "y": 500 }));
    }
}
