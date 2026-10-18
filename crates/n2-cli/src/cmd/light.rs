//! `light`: a static colour, saved looks, and per-key maps.

use crate::cli::{LightCmd, LookCmd};
use crate::cmd::{Ctx, store_for, store_label};
use crate::out::{Out, list_block};
use crate::spec::parse_colour;
use crate::table::Table;
use crate::tips::nearest;
use anyhow::{Result, bail};
use n2_data::{Capability, ErrorKind, Rgb, Subject};
use n2_device::WriteGate;
use n2_device::read;
use n2_device::{Intent, Need};
use n2_settings::{KeyLayout, Look, LookStore};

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
    let layout = KeyLayout::for_lighting(l);
    let mut t = Table::fields(format!("{} lighting", d.def.name));
    t.push([
        "protocol".to_string(),
        format!("{:?}", l.protocol).to_lowercase(),
    ]);
    t.push([
        "leds".to_string(),
        format!("{} ({} x {})", l.led_count(), l.rows, l.cols),
    ]);
    if let Some(b) = brightness {
        t.push(["brightness".to_string(), format!("{b}%")]);
    }
    if let Some(k) = layout {
        t.push(["layout".to_string(), k.name.clone()]);
    }
    let mut out = Out::one(t);
    if let Some(k) = layout {
        let names = k.key_names();
        let mut kt = Table::new(&["KEY NAMES"]).title(format!("keys ({})", k.name));
        kt.push([list_block(&names, 56)]);
        out.push(kt);
    }
    let saved = LookStore::default_dir().list().unwrap_or_default();
    if !saved.is_empty() {
        let mut lt = Table::new(&["NAME"]).title("saved looks");
        for n in &saved {
            lt.push([n.as_str()]);
        }
        out.push(lt);
    }
    Ok(out)
}

/// A look's colour for a table cell.
fn colour_text(l: &Look) -> String {
    l.colour.map_or_else(|| "-".to_string(), Rgb::to_hex)
}

/// `1=#ff0000 3=#00ff00`, broken into lines.
fn keys_text(l: &Look) -> String {
    let keys: Vec<String> = l
        .keys
        .iter()
        .map(|(i, c)| format!("{i}={}", c.to_hex()))
        .collect();
    let words: Vec<&str> = keys.iter().map(String::as_str).collect();
    list_block(&words, 44)
}

fn apply(ctx: &Ctx<'_>, look: &Look, volatile: bool) -> Result<Out> {
    let d = ctx
        .reg
        .resolve(ctx.pid, Need::Cap(Capability::Lighting), Intent::Write)?;
    let want = store_for(volatile);
    let gate = WriteGate::new(&d)?;
    let applied = look.apply(&gate, want)?;
    let mut t = Table::new(&["FIELD", "REQUESTED", "RESULT"])
        .title(format!("light ({})", store_label(volatile)));
    if !look.name.is_empty() {
        t.push(["look", look.name.as_str(), "applied"]);
    }
    if look.colour.is_some() {
        t.push([
            "colour".to_string(),
            colour_text(look),
            "applied".to_string(),
        ]);
    }
    if !look.keys.is_empty() {
        t.push([
            format!("keys ({})", look.keys.len()),
            keys_text(look),
            "applied".to_string(),
        ]);
    }
    t.push([
        "store".to_string(),
        store_label(volatile).to_string(),
        if want.is_persist() == applied.store.is_persist() {
            store_label(!applied.store.is_persist()).to_string()
        } else {
            "session only (this device or look cannot be stored onboard)".to_string()
        },
    ]);
    let mut out = Out::one(t);
    out.notes(
        "note",
        &["lighting is write-only: colours cannot be read back to verify".to_string()],
    );
    Ok(out)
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

fn looks_cmd(ctx: &Ctx<'_>, action: Option<LookCmd>) -> Result<Out> {
    match action.unwrap_or(LookCmd::List) {
        LookCmd::List => {
            let store = LookStore::default_dir();
            let mut t = Table::new(&["NAME", "COLOUR", "KEYS"])
                .title("saved looks")
                .right(2)
                .when_empty("no saved looks");
            for name in store.list()? {
                match store.load(&name) {
                    Ok(l) => t.push([name, colour_text(&l), l.keys.len().to_string()]),
                    Err(e) => t.push([name, format!("unreadable: {e:#}"), String::new()]),
                }
            }
            Ok(Out::one(t))
        }
        LookCmd::Show { name } => {
            let l = load_look(&name)?;
            let mut t = Table::fields(format!("look {name}"));
            t.push(["colour".to_string(), colour_text(&l)]);
            t.push(["keys".to_string(), l.keys.len().to_string()]);
            let mut out = Out::one(t);
            if !l.keys.is_empty() {
                let mut kt = Table::new(&["LED", "COLOUR"]).title("per-key").right(0);
                for (i, c) in &l.keys {
                    kt.push([i.to_string(), c.to_hex()]);
                }
                out.push(kt);
            }
            Ok(out)
        }
        LookCmd::Save { name, colour, keys } => {
            LookStore::default_dir().path(&name)?;
            let look = build_look(&name, colour.as_deref(), &keys, device_layout(ctx))?;
            let p = LookStore::default_dir().save(&look)?;
            let mut t = Table::fields("saved look");
            t.push(["name".to_string(), name]);
            t.push(["colour".to_string(), colour_text(&look)]);
            t.push(["keys".to_string(), look.keys.len().to_string()]);
            t.push(["path".to_string(), p.display().to_string()]);
            Ok(Out::one(t))
        }
        LookCmd::Delete { name } => {
            if !LookStore::default_dir().delete(&name)? {
                return Err(missing(&name));
            }
            let mut t = Table::new(&["LOOK", "RESULT"]).title("delete look");
            t.push([name.as_str(), "deleted"]);
            Ok(Out::one(t))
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
        let l = build_look(
            "w",
            Some("ff0000"),
            &["2=00ff00".into(), "5=0000ff".into()],
            None,
        )
        .unwrap();
        assert_eq!(colour_text(&l), "#ff0000");
        assert_eq!(keys_text(&l), "2=#00ff00, 5=#0000ff");
        assert_eq!(colour_text(&Look::named("x")), "-");
    }
}
