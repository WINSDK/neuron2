//! `battery`: charge level and charging state (read-only).

use crate::cmd::Ctx;
use crate::out::Out;
use crate::table::Table;
use anyhow::Result;
use n2_data::Capability;
use n2_device::read;
use n2_device::{Intent, Need};

pub fn run(ctx: &Ctx<'_>) -> Result<Out> {
    let d = ctx
        .reg
        .resolve(ctx.pid, Need::Cap(Capability::Battery), Intent::Read)?;
    let (pct, charging) = read::battery(&d)?;
    Ok(render(pct, charging))
}

fn render(pct: u8, charging: bool) -> Out {
    let mut t = Table::new(&["LEVEL", "STATE"]).title("battery").right(0);
    t.push([
        format!("{pct}%"),
        if charging { "charging" } else { "not charging" }.to_string(),
    ]);
    Out::one(t)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn shapes() {
        let s = render(80, true).ascii();
        assert!(s.contains("| LEVEL | STATE    |"), "{s}");
        assert!(s.contains("|   80% | charging |"), "{s}");
        assert!(render(5, false).ascii().contains("| not charging |"));
    }
}
