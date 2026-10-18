//! `bind`: what a button on the device does, written to the device's own memory.

use crate::cli::BindCmd;
use crate::cmd::Ctx;
use crate::out::{Change, Out, change_table};
use crate::spec;
use crate::table::Table;
use anyhow::{Result, bail};
use n2_data::{ButtonSlot, Capability, DeviceDef, ErrorKind, Store, Subject};
use n2_device::{ButtonRecord, Device, WriteGate};
use n2_device::{Intent, Need};
use n2_settings::bindings::{BindingSet, Button, decode, encode, read_record, record};
use n2_wire::hex::to_hex;

pub fn run(ctx: &Ctx<'_>, action: Option<BindCmd>) -> Result<Out> {
    match action.unwrap_or(BindCmd::List { slot: 0 }) {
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

/// Where a button write lands, for table titles.
fn where_label(persist: bool) -> &'static str {
    if persist {
        "onboard, not hardware-proven"
    } else {
        "live profile"
    }
}

/// How a record reads to a human: `key:g`, or its raw bytes when it is not a function we model.
#[must_use]
pub fn describe_record(rec: ButtonRecord) -> String {
    match decode(rec) {
        Some(o) => spec::describe_output(o),
        None => format!("record {}", to_hex(rec)),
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
    let mut t = Table::new(&["BUTTON", "STOCK", "STATE", "BINDING"])
        .title(format!("{} (profile {slot})", d.def.name))
        .right(0)
        .when_empty("the definition lists no buttons");
    for b in &d.def.buttons {
        let stock = spec::key_name(b.stock_usage);
        match read_record(&d, which, Button(b.id)) {
            Ok(rec) => {
                let factory = rec == record::stock(b.stock_usage);
                t.push([
                    b.id.to_string(),
                    stock,
                    if factory { "factory" } else { "custom" }.to_string(),
                    describe_record(rec),
                ]);
            }
            Err(e) => t.push([
                b.id.to_string(),
                stock,
                "unreadable".to_string(),
                format!("read failed: {e:#}"),
            ]),
        }
    }
    Ok(Out::one(t))
}

/// The binding a button currently has in the live profile, when it can be read.
fn current(d: &Device, button: Button) -> Option<String> {
    read_record(d, ButtonSlot::Direct, button)
        .ok()
        .map(describe_record)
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
    let was = current(&d, button);
    let mut set = BindingSet::new();
    set.bind(button, out);
    let gate = WriteGate::new(&d)?;
    let outcome = set.apply(&gate, Store::from_persist(persist), allow_unverified)?;
    if let Some((b, why)) = outcome.failed.into_iter().next() {
        return Err(why.context(format!("button {b} was not written")));
    }
    let want = encode(out);
    let got = read_record(&d, ButtonSlot::Direct, button)?;
    Ok(Out::one(change_table(
        &format!("bind set ({})", where_label(persist)),
        &[Change::new(
            format!("button {button}"),
            was,
            spec::describe_output(out),
            describe_record(got),
            got == want,
        )],
    )))
}

fn clear(ctx: &Ctx<'_>, button: Button, persist: bool) -> Result<Out> {
    let d = ctx.reg.resolve(
        ctx.pid,
        Need::Cap(Capability::ButtonFunction),
        Intent::Write,
    )?;
    let usage = stock_usage(&d.def, button)?;
    let rec = record::stock(usage);
    let was = current(&d, button);
    let gate = WriteGate::new(&d)?;
    gate.write_button(button.0, rec, Store::from_persist(persist))?;
    let got = read_record(&d, ButtonSlot::Direct, button)?;
    Ok(Out::one(change_table(
        &format!("bind clear ({})", where_label(persist)),
        &[Change::new(
            format!("button {button}"),
            was,
            format!("factory ({})", spec::key_name(usage)),
            describe_record(got),
            got == rec,
        )],
    )))
}

fn clear_all(ctx: &Ctx<'_>, persist: bool) -> Result<Out> {
    let d = ctx.reg.resolve(
        ctx.pid,
        Need::Cap(Capability::ButtonFunction),
        Intent::Write,
    )?;
    let before: Vec<(u8, Option<String>)> = d
        .def
        .buttons
        .iter()
        .map(|b| (b.id, current(&d, Button(b.id))))
        .collect();
    let gate = WriteGate::new(&d)?;
    let outcome = BindingSet::restore_stock(&gate, Store::from_persist(persist))?;
    let mut changes = Vec::new();
    for b in &outcome.written {
        let Some(def) = d.def.button(b.0) else {
            continue;
        };
        let rec = record::stock(def.stock_usage);
        let got = read_record(&d, ButtonSlot::Direct, *b).ok();
        changes.push(Change::new(
            format!("button {b}"),
            before
                .iter()
                .find(|(id, _)| *id == b.0)
                .and_then(|(_, w)| w.clone()),
            format!("factory ({})", spec::key_name(def.stock_usage)),
            got.map_or_else(|| "?".to_string(), describe_record),
            got == Some(rec),
        ));
    }
    let mut out = Out::one(change_table(
        &format!("bind clear --all ({})", where_label(persist)),
        &changes,
    ));
    if !outcome.failed.is_empty() {
        let mut t = Table::new(&["BUTTON", "ERROR"])
            .title("not restored")
            .right(0);
        for (b, why) in &outcome.failed {
            t.push([b.to_string(), format!("{why:#}")]);
        }
        out.push(t);
    }
    Ok(out)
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
