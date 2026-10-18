//! `bind`: what a button on the device does, written to the device's own memory.

use super::{Ctx, verdict};
use crate::cli::BindCmd;
use crate::out::{Out, add_line, pid_hex, table};
use crate::spec;
use anyhow::{Result, bail};
use n2_data::{ButtonSlot, Capability, DeviceDef, ErrorKind, Store, Subject};
use n2_device::{ButtonRecord, Device, WriteGate};
use n2_device::{Intent, Need};
use n2_settings::bindings::{BindingSet, Button, decode, encode, read_record, record};
use n2_wire::hex::to_hex;
use serde_json::json;

pub fn run(ctx: &Ctx<'_>, action: BindCmd) -> Result<Out> {
    match action {
        BindCmd::List { slot } => list(ctx, slot),
        BindCmd::Set {
            button,
            output,
            persist,
            allow_unverified,
        } => set(ctx, button, &output, persist, allow_unverified),
        BindCmd::Clear {
            button,
            all,
            persist,
        } => match (button, all) {
            (Some(b), false) => clear(ctx, b, persist),
            _ => clear_all(ctx, persist),
        },
    }
}

/// How a record reads to a human: `key:g`, or its raw bytes when it is not a function we model.
#[must_use]
pub fn describe_record(rec: ButtonRecord) -> String {
    match decode(rec) {
        Some(o) => spec::describe_output(o),
        None => format!("record {}", to_hex(&rec.0)),
    }
}

/// The definition must list the button; the error names the ones it does.
fn stock_usage(def: &DeviceDef, button: Button) -> Result<u8> {
    match def.button(button.0) {
        Some(b) => Ok(b.stock_usage),
        None if def.buttons.is_empty() => {
            bail!(ErrorKind::BadInput(Subject::Button).error(format!(
                "{} has no button table in its definition, so its buttons cannot be bound",
                def.name
            )))
        }
        None => {
            let known: Vec<String> = def.buttons.iter().map(|b| b.id.to_string()).collect();
            bail!(ErrorKind::BadInput(Subject::Button).error(format!(
                "{} has no button {button} (0x{:02x}); its buttons are {}",
                def.name,
                button.0,
                known.join(", ")
            )))
        }
    }
}

fn list(ctx: &Ctx<'_>, slot: u8) -> Result<Out> {
    let Some(which) = ButtonSlot::from_byte(slot) else {
        bail!(ErrorKind::BadInput(Subject::Button).error(format!(
            "profile slot {slot} does not exist (0 is the live profile, 1 to 5 the onboard ones)"
        )));
    };
    let d = ctx
        .reg
        .resolve(ctx.pid, Need::Cap(Capability::ButtonFunction), Intent::Read)?;
    let mut rows = Vec::new();
    let mut cells: Vec<Vec<String>> = Vec::new();
    for b in &d.def.buttons {
        let stock = spec::key_name(b.stock_usage);
        match read_record(&d, which, Button(b.id)) {
            Ok(rec) => {
                let factory = rec == record::stock(b.stock_usage);
                rows.push(json!({
                    "id": b.id,
                    "stock": stock,
                    "record": to_hex(&rec.0),
                    "bind": decode(rec).map(spec::describe_output),
                    "factory": factory,
                }));
                cells.push(vec![
                    b.id.to_string(),
                    stock,
                    format!(
                        "{}{}",
                        describe_record(rec),
                        if factory { "  (factory)" } else { "" }
                    ),
                ]);
            }
            Err(e) => {
                rows.push(json!({ "id": b.id, "stock": stock, "error": format!("{e:#}") }));
                cells.push(vec![b.id.to_string(), stock, format!("read failed: {e:#}")]);
            }
        }
    }
    let mut text = format!("{} (profile {slot})", d.def.name);
    if d.def.buttons.is_empty() {
        text.push_str("\n(the definition lists no buttons)");
    } else {
        text.push('\n');
        text.push_str(&table(&["BUTTON", "STOCK", "BINDING"], &cells));
    }
    Ok(Out::new(
        json!({ "device": d.def.name, "pid": pid_hex(d.pid), "profile": slot, "buttons": rows }),
        text,
    ))
}

fn set(
    ctx: &Ctx<'_>,
    button: Button,
    output: &str,
    persist: bool,
    allow_unverified: bool,
) -> Result<Out> {
    let out = spec::parse_output(output)?;
    let d = ctx.reg.resolve(
        ctx.pid,
        Need::Cap(Capability::ButtonFunction),
        Intent::Write,
    )?;
    let mut set = BindingSet::new();
    set.bind(button, out);
    let gate = WriteGate::new(&d)?;
    let outcome = set.apply(&gate, Store::from_persist(persist), allow_unverified)?;
    if let Some((b, why)) = outcome.failed.into_iter().next() {
        return Err(why.context(format!("button {b} was not written")));
    }
    let want = encode(out);
    let ok = read_record(&d, ButtonSlot::Direct, button)? == want;
    let desc = spec::describe_output(out);
    Ok(Out::new(
        json!({ "button": button.0, "bind": desc, "record": to_hex(&want.0), "persist": persist, "verified": ok }),
        format!("button {button} -> {desc}  [{}]", verdict(ok)),
    ))
}

fn clear(ctx: &Ctx<'_>, button: Button, persist: bool) -> Result<Out> {
    let d = ctx.reg.resolve(
        ctx.pid,
        Need::Cap(Capability::ButtonFunction),
        Intent::Write,
    )?;
    let usage = stock_usage(&d.def, button)?;
    let rec = record::stock(usage);
    let gate = WriteGate::new(&d)?;
    gate.write_button(button.0, rec, Store::from_persist(persist))?;
    let ok = read_record(&d, ButtonSlot::Direct, button)? == rec;
    let name = spec::key_name(usage);
    Ok(Out::new(
        json!({ "button": button.0, "bind": null, "factory": name, "persist": persist, "verified": ok }),
        format!("button {button} -> factory ({name})  [{}]", verdict(ok)),
    ))
}

fn clear_all(ctx: &Ctx<'_>, persist: bool) -> Result<Out> {
    let d = ctx.reg.resolve(
        ctx.pid,
        Need::Cap(Capability::ButtonFunction),
        Intent::Write,
    )?;
    let gate = WriteGate::new(&d)?;
    let outcome = BindingSet::restore_stock(&gate, Store::from_persist(persist))?;
    let ok = outcome.is_clean() && all_factory(&d);
    let written: Vec<u8> = outcome.written.iter().map(|b| b.0).collect();
    let failed: Vec<serde_json::Value> = outcome
        .failed
        .iter()
        .map(|(b, why)| json!({ "button": b.0, "error": format!("{why:#}") }))
        .collect();
    let mut text = format!("{} button(s) -> factory  [{}]", written.len(), verdict(ok));
    for (b, why) in &outcome.failed {
        add_line(&mut text, &format!("  button {b}: {why:#}"));
    }
    Ok(Out::new(
        json!({ "restored": written, "failed": failed, "persist": persist, "verified": ok }),
        text,
    ))
}

fn all_factory(d: &Device) -> bool {
    d.def.buttons.iter().all(|b| {
        read_record(d, ButtonSlot::Direct, Button(b.id))
            .is_ok_and(|r| r == record::stock(b.stock_usage))
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::testing::naga_def;

    #[test]
    fn only_listed_buttons_are_bindable() {
        let d = naga_def();
        assert_eq!(stock_usage(&d, Button(0x40)).unwrap(), 0x1e);
        let e = stock_usage(&d, Button(9)).unwrap_err().to_string();
        assert!(
            e.contains("has no button 9 (0x09)") && e.contains("its buttons are 64"),
            "{e}"
        );
        let mut empty = naga_def();
        empty.buttons.clear();
        assert!(
            stock_usage(&empty, Button(0x40))
                .unwrap_err()
                .to_string()
                .contains("no button table")
        );
    }

    #[test]
    fn records_read_as_binds_or_hex() {
        assert_eq!(
            describe_record(ButtonRecord([2, 2, 1, 0x16, 0, 0, 0])),
            "key:ctrl+s"
        );
        assert_eq!(describe_record(record::stock(0x1e)), "key:1");
        assert_eq!(
            describe_record(ButtonRecord([9, 1, 2, 3, 0, 0, 0])),
            "record 09010203000000"
        );
    }
}
