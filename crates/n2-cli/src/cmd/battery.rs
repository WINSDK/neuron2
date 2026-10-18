//! `battery`: charge level and charging state (read-only).

use super::Ctx;
use crate::out::Out;
use crate::reading;
use crate::session::{self, Intent, Need};
use anyhow::Result;
use n2_data::Capability;
use serde_json::json;

pub fn run(ctx: &Ctx<'_>) -> Result<Out> {
    let d = session::resolve(
        ctx.reg,
        ctx.pid,
        Need::Cap(Capability::Battery),
        Intent::Read,
    )?;
    let (pct, charging) = reading::battery(&d)?;
    Ok(render(pct, charging))
}

fn render(pct: u8, charging: bool) -> Out {
    Out::new(
        json!({ "percent": pct, "charging": charging }),
        format!(
            "Battery: {pct}%{}",
            if charging { " (charging)" } else { "" }
        ),
    )
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn shapes() {
        let o = render(80, true);
        assert_eq!(o.json, json!({ "percent": 80, "charging": true }));
        assert_eq!(o.text, "Battery: 80% (charging)");
        assert_eq!(render(5, false).text, "Battery: 5%");
    }
}
