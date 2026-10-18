//! `dpi`: the active sensitivity, and the stage list the DPI button cycles through.

use crate::cli::{DpiArgs, DpiCmd};
use crate::cmd::{Ctx, store_for, store_label};
use crate::out::{Change, Out, change_table};
use crate::table::Table;
use anyhow::{Result, bail};
use n2_data::{Capability, DpiStage, ErrorKind, Store, Subject};
use n2_device::WriteGate;
use n2_device::read;
use n2_device::writes::payload::MAX_DPI_STAGES as MAX_STAGES;
use n2_device::{Intent, Need};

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

fn pair(x: u16, y: u16) -> String {
    format!("{x} x {y}")
}

fn active(ctx: &Ctx<'_>, value: Option<u16>, y: Option<u16>, volatile: bool) -> Result<Out> {
    let Some(x) = value else {
        if y.is_some() {
            bail!("--y needs a horizontal DPI value too: `neuron2 dpi 1600 --y 800`");
        }
        let d = ctx
            .reg
            .resolve(ctx.pid, Need::Cap(Capability::Dpi), Intent::Read)?;
        let (x, y) = read::dpi(&d)?;
        let mut t = Table::new(&["X", "Y"]).title("DPI").right(0).right(1);
        t.push([x.to_string(), y.to_string()]);
        return Ok(Out::one(t));
    };
    let y = y.unwrap_or(x);
    let d = ctx
        .reg
        .resolve(ctx.pid, Need::Cap(Capability::SetDpi), Intent::Write)?;
    let store = store_for(volatile);
    let was = read::dpi_in(&d, store).ok().map(|(x, y)| pair(x, y));
    let gate = WriteGate::new(&d)?;
    gate.set_dpi(x, y, store)?;
    let (gx, gy) = read::dpi_in(&d, store)?;
    let ok = (gx, gy) == (x, y);
    Ok(Out::one(change_table(
        &format!("DPI ({})", store_label(volatile)),
        &[Change::new("dpi", was, pair(x, y), pair(gx, gy), ok)],
    )))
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

/// `400 / 800x500 / 1600`: one stage per slot, `x` only when the axes differ.
fn stage_list(st: &[DpiStage]) -> String {
    if st.is_empty() {
        return "(none)".to_string();
    }
    st.iter()
        .map(|s| {
            if s.x == s.y {
                s.x.to_string()
            } else {
                format!("{}x{}", s.x, s.y)
            }
        })
        .collect::<Vec<_>>()
        .join(" / ")
}

/// The stage table: one row per stage, the active one marked.
fn stage_table(st: &[DpiStage], active: Option<u8>) -> Table {
    let mut t = Table::new(&["STAGE", "X", "Y", "ACTIVE"])
        .title("DPI stages")
        .right(0)
        .right(1)
        .right(2)
        .when_empty("no stages reported");
    for (i, s) in st.iter().enumerate() {
        t.push([
            (i + 1).to_string(),
            s.x.to_string(),
            s.y.to_string(),
            if Some(i as u8) == active { "*" } else { "" }.to_string(),
        ]);
    }
    t
}

fn stages(ctx: &Ctx<'_>, values: &[u16], active: u8, volatile: bool) -> Result<Out> {
    if values.is_empty() {
        let d = ctx
            .reg
            .resolve(ctx.pid, Need::AnyOf(&[Capability::DpiStages]), Intent::Read)?;
        let t = read::dpi_stages(&d, Store::Volatile)?;
        return Ok(Out::one(stage_table(&t.stages, t.active)));
    }
    if values.len() > MAX_STAGES {
        bail!(ErrorKind::BadInput(Subject::DpiStages).error(format!(
            "dpi stages need 1 to {MAX_STAGES} values, got {}",
            values.len()
        )));
    }
    validate_active(active, values.len())?;
    let want: Vec<DpiStage> = values.iter().map(|&v| DpiStage::symmetric(v)).collect();
    let d = ctx
        .reg
        .resolve(ctx.pid, Need::Cap(Capability::SetDpiStages), Intent::Write)?;
    let store = store_for(volatile);
    let before = read::dpi_stages(&d, store).ok();
    let gate = WriteGate::new(&d)?;
    gate.set_dpi_stages(&want, active - 1, store)?;
    let t = read::dpi_stages(&d, store)?;
    let active_text =
        |a: Option<u8>| a.map_or_else(|| "?".to_string(), |i| (u16::from(i) + 1).to_string());
    let changes = [
        Change::new(
            "stages",
            before.as_ref().map(|b| stage_list(&b.stages)),
            stage_list(&want),
            stage_list(&t.stages),
            t.stages == want,
        ),
        Change::new(
            "active stage",
            before.as_ref().map(|b| active_text(b.active)),
            active.to_string(),
            active_text(t.active),
            t.active == Some(active - 1),
        ),
    ];
    Ok(Out::one(change_table(
        &format!("DPI stages ({})", store_label(volatile)),
        &changes,
    ))
    .with(stage_table(&t.stages, t.active)))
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
        assert_eq!(stage_list(&st), "400 / 800x500 / 1600");
        assert_eq!(stage_list(&[]), "(none)");
        let s = Out::one(stage_table(&st, Some(1))).ascii();
        assert!(s.contains("| STAGE |    X |    Y | ACTIVE |"), "{s}");
        assert!(s.contains("|     2 |  800 |  500 | *      |"), "{s}");
        let none = Out::one(stage_table(&[], None)).ascii();
        assert!(none.contains("no stages reported"), "{none}");
    }
}
