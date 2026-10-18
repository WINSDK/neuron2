//! `light`: a static colour, saved looks, and per-key maps.

use crate::cli::{LightCmd, LookCmd};
use crate::cmd::{Ctx, store_for};
use crate::out::{Out, add_line};
use crate::spec::parse_colour;
use crate::tips::nearest;
use anyhow::{Result, bail};
use n2_data::{Capability, ErrorKind, Rgb, Subject};
use n2_device::WriteGate;
use n2_device::read;
use n2_device::{Intent, Need};
use n2_settings::{KeyLayout, Look, LookStore};
use serde_json::{Value, json};
use std::fmt::Write as _;

pub fn run(ctx: &Ctx<'_>, action: Option<LightCmd>) -> Result<Out> {
    match action.unwrap_or(LightCmd::Show) {
        LightCmd::Show => show(ctx),
        LightCmd::Static { colour, volatile } => {
            let look = Look::solid("", parse_colour(&colour)?);
            apply(ctx, &look, volatile)
        }
        LightCmd::Keys {
            assigns,
            base,
            volatile,
        } => {
            let layout = device_layout(ctx);
            let look = build_look("", base.as_deref(), &assigns, layout)?;
            apply(ctx, &look, volatile)
        }
        LightCmd::Look { action } => looks_cmd(ctx, action),
    }
}

/// The key layout of the device that would be painted, when one is connected and known.
fn device_layout(ctx: &Ctx<'_>) -> Option<&'static KeyLayout> {
    let c = ctx
        .reg
        .candidates(ctx.pid, Need::Cap(Capability::Lighting))
        .ok()?;
    c.first()
        .and_then(|c| c.def.lighting.as_ref())
        .and_then(KeyLayout::for_lighting)
}

/// One `KEY=COLOUR` entry: `KEY` is an LED index (`12`) or a key name from the layout (`w`, `esc`).
pub fn parse_assign(s: &str, layout: Option<&KeyLayout>) -> Result<(u16, Rgb)> {
    let Some((key, col)) = s.split_once('=') else {
        bail!("'{s}' is not KEY=COLOUR, like 12=ff0000 or w=red")
    };
    let key = key.trim();
    let colour = parse_colour(col)?;
    if let Ok(i) = key.parse::<u16>() {
        return Ok((i, colour));
    }
    let layout = layout.or_else(|| KeyLayout::all().first());
    match layout.and_then(|l| l.led_index(key)) {
        Some(i) => Ok((i, colour)),
        None => bail!("'{key}' is not an LED index or a known key name (see `neuron2 light show`)"),
    }
}

/// A look from CLI text: an optional whole-device colour and `KEY=COLOUR` entries.
pub fn build_look(
    name: &str,
    colour: Option<&str>,
    assigns: &[String],
    layout: Option<&KeyLayout>,
) -> Result<Look> {
    let mut look = Look::named(name);
    look.colour = colour.map(parse_colour).transpose()?;
    for a in assigns {
        let (i, c) = parse_assign(a, layout)?;
        look.set_key(i, c);
    }
    if look.is_empty() {
        bail!("a look needs a colour, per-key entries, or both");
    }
    Ok(look)
}

fn show(ctx: &Ctx<'_>) -> Result<Out> {
    let d = ctx
        .reg
        .resolve(ctx.pid, Need::Cap(Capability::Lighting), Intent::Read)?;
    let Some(l) = d.def.lighting.as_ref() else {
        bail!(ErrorKind::NoMatch.error("no connected device has lighting"))
    };
    let brightness = if d.def.supports(Capability::Brightness) {
        read::brightness_percent(&d).ok()
    } else {
        None
    };
    let proto = format!("{:?}", l.protocol).to_lowercase();
    let layout = KeyLayout::for_lighting(l);
    let mut text = format!(
        "{}: {proto} lighting, {} LEDs ({} x {})",
        d.def.name,
        l.led_count(),
        l.rows,
        l.cols
    );
    if let Some(b) = brightness {
        let _ = write!(text, ", brightness {b}%");
    }
    if let Some(k) = layout {
        add_line(
            &mut text,
            &format!("key names ({}): {}", k.name, k.key_names().join(" ")),
        );
    }
    let saved = LookStore::default_dir().list().unwrap_or_default();
    if !saved.is_empty() {
        add_line(&mut text, &format!("saved looks: {}", saved.join(", ")));
    }
    Ok(Out::new(
        json!({
            "name": d.def.name,
            "protocol": proto,
            "rows": l.rows,
            "cols": l.cols,
            "leds": l.led_count(),
            "brightness": brightness,
            "layout": layout.map(|k| &k.name),
            "key_names": layout.map(KeyLayout::key_names),
            "looks": saved,
        }),
        text,
    ))
}

fn look_json(l: &Look) -> Value {
    json!({
        "name": l.name,
        "colour": l.colour.map(Rgb::to_hex),
        "keys": l.keys.iter().map(|(i, c)| (i.to_string(), Value::String(c.to_hex()))).collect::<serde_json::Map<_, _>>(),
    })
}

fn look_text(l: &Look) -> String {
    let mut parts = Vec::new();
    if let Some(c) = l.colour {
        parts.push(format!("colour {}", c.to_hex()));
    }
    if !l.keys.is_empty() {
        let k: Vec<String> = l
            .keys
            .iter()
            .map(|(i, c)| format!("{i}={}", c.to_hex()))
            .collect();
        parts.push(format!("keys {}", k.join(" ")));
    }
    format!(
        "{}: {}",
        if l.name.is_empty() {
            "(unsaved)"
        } else {
            &l.name
        },
        parts.join("; ")
    )
}

fn apply(ctx: &Ctx<'_>, look: &Look, volatile: bool) -> Result<Out> {
    let d = ctx
        .reg
        .resolve(ctx.pid, Need::Cap(Capability::Lighting), Intent::Write)?;
    let want = store_for(volatile);
    let gate = WriteGate::new(&d)?;
    let applied = look.apply(&gate, want)?;
    let mut text = format!("light -> {}", look_text(look));
    if volatile {
        text.push_str(" (session only)");
    } else if !applied.store.is_persist() {
        text.push_str(" (session only: this device or look cannot be stored onboard)");
    }
    Ok(Out::new(
        json!({ "applied": look_json(look), "persist": applied.store.is_persist(), "requested_persist": want.is_persist() }),
        text,
    ))
}

/// The "no such look" error with the closest saved name.
fn missing(name: &str) -> anyhow::Error {
    let names = LookStore::default_dir().list().unwrap_or_default();
    match nearest(name, names.iter().map(String::as_str)) {
        Some(near) => ErrorKind::NotFound(Subject::Look)
            .error(format!("no look named '{name}' (did you mean '{near}'?)"))
            .into(),
        None => ErrorKind::NotFound(Subject::Look)
            .error(format!("no look named '{name}'"))
            .into(),
    }
}

/// Load a saved look, with a did-you-mean on a miss.
pub fn load_look(name: &str) -> Result<Look> {
    if LookStore::default_dir().path(name)?.exists() {
        LookStore::default_dir().load(name)
    } else {
        Err(missing(name))
    }
}

fn looks_cmd(ctx: &Ctx<'_>, action: LookCmd) -> Result<Out> {
    match action {
        LookCmd::List => {
            let names = LookStore::default_dir().list()?;
            let text = if names.is_empty() {
                "no saved looks".to_string()
            } else {
                names.join("\n")
            };
            Ok(Out::new(json!({ "looks": names }), text))
        }
        LookCmd::Show { name } => {
            let l = load_look(&name)?;
            Ok(Out::new(look_json(&l), look_text(&l)))
        }
        LookCmd::Save { name, colour, keys } => {
            LookStore::default_dir().path(&name)?;
            let look = build_look(&name, colour.as_deref(), &keys, device_layout(ctx))?;
            let p = LookStore::default_dir().save(&look)?;
            Ok(Out::new(
                json!({ "saved": look_json(&look), "path": p.display().to_string() }),
                format!("saved look '{name}' -> {}", p.display()),
            ))
        }
        LookCmd::Delete { name } => {
            if !LookStore::default_dir().delete(&name)? {
                return Err(missing(&name));
            }
            Ok(Out::new(
                json!({ "deleted": name }),
                format!("deleted look '{name}'"),
            ))
        }
        LookCmd::Apply { name, volatile } => {
            let look = load_look(&name)?;
            apply(ctx, &look, volatile)
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn looks_are_built_from_text() {
        let l = build_look("w", Some("ff8000"), &["3=red".into(), "1=00f".into()], None).unwrap();
        assert_eq!(l.colour, Some(Rgb::new(255, 128, 0)));
        assert_eq!(l.keys.keys().copied().collect::<Vec<_>>(), vec![1, 3]);
        assert!(build_look("w", None, &[], None).is_err());
        assert!(build_look("w", Some("nope"), &[], None).is_err());
        assert!(build_look("w", None, &["x".into()], None).is_err());
    }

    #[test]
    fn keys_may_be_named_through_the_layout() {
        let layout = KeyLayout::all().first().expect("an embedded layout");
        let by_name = parse_assign("esc=red", Some(layout)).unwrap();
        assert_eq!(Some(by_name.0), layout.led_index("esc"));
        assert_eq!(by_name.1, Rgb::new(255, 0, 0));
        assert_eq!(parse_assign("7=fff", Some(layout)).unwrap().0, 7);
        let e = parse_assign("nokey=red", Some(layout))
            .unwrap_err()
            .to_string();
        assert!(e.contains("not an LED index or a known key name"), "{e}");
    }

    #[test]
    fn look_rendering() {
        let l = build_look("w", Some("ff0000"), &["2=00ff00".into()], None).unwrap();
        assert_eq!(look_text(&l), "w: colour #ff0000; keys 2=#00ff00");
        assert_eq!(look_json(&l)["keys"]["2"], "#00ff00");
        assert_eq!(look_json(&l)["colour"], "#ff0000");
    }
}
