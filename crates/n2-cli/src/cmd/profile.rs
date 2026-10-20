//! `profile`: named bundles of onboard settings, saved in the run root and written to the device
//! as one. Capture, diff and backup read the device; apply writes through the gate.

use crate::cli::ProfileCmd;
use crate::cmd::Ctx;
use crate::out::{Out, list_block, pid_hex};
use crate::table::Table;
use crate::tips::nearest;
use anyhow::{Context, Result, bail};
use n2_data::{ButtonSlot, Capability, ErrorKind, Store, Subject};
use n2_device::Device;
use n2_device::{Intent, Need};
use n2_settings::{
    ApplyOptions, Profile, ProfileEntry, ProfileStore, active, name_conflict,
    profile::backup::Backup, profile::backup::now_unix, profile::migrate, set_active,
};

pub fn run(ctx: &Ctx<'_>, action: Option<ProfileCmd>) -> Result<Out> {
    match action.unwrap_or(ProfileCmd::List) {
        ProfileCmd::List => Ok(list()),
        ProfileCmd::Show { name } => show(&name),
        ProfileCmd::Apply {
            name,
            volatile,
            persist,
            allow_unverified,
        } => apply(ctx, &name, volatile, persist, allow_unverified),
        ProfileCmd::Save {
            name,
            look,
            persist,
        } => save(ctx, &name, look.as_deref(), persist),
        ProfileCmd::Delete { name } => delete(&name),
        ProfileCmd::Diff { a, b } => diff(ctx, &a, b.as_deref()),
        ProfileCmd::Backup => backup(ctx),
    }
}

fn store_name(persist: bool) -> &'static str {
    if persist { "onboard" } else { "session only" }
}

pub fn list() -> Out {
    let store = ProfileStore::default_dir();
    let act = active();
    let mut t = Table::new(&[
        "ACTIVE",
        "PROFILE",
        "STORE",
        "DPI",
        "STAGES",
        "POLLING",
        "BRIGHTNESS",
        "LOOK",
        "BINDS",
    ])
    .title("profiles")
    .right(3)
    .right(6)
    .right(8)
    .when_empty("no saved profiles");
    let dash = || "-".to_string();
    let mut notes = Vec::new();
    for e in store.entries() {
        match e {
            ProfileEntry::Ok(l) => {
                let p = &l.profile;
                let is_active = act
                    .as_deref()
                    .is_some_and(|a| ProfileStore::file_key(a) == ProfileStore::file_key(&p.name));
                t.push([
                    if is_active { "*" } else { "" }.to_string(),
                    p.name.clone(),
                    store_name(p.persist).to_string(),
                    p.dpi.map_or_else(dash, |d| d.to_string()),
                    if p.dpi_stages.is_empty() {
                        dash()
                    } else {
                        p.dpi_stages
                            .iter()
                            .map(ToString::to_string)
                            .collect::<Vec<_>>()
                            .join("/")
                    },
                    p.polling_hz.map_or_else(dash, |h| format!("{h} Hz")),
                    p.brightness.map_or_else(dash, |b| format!("{b}%")),
                    p.look
                        .as_ref()
                        .map_or_else(dash, |l| match (l.colour, l.keys.len()) {
                            (Some(c), 0) => c.to_hex(),
                            (Some(c), n) => format!("{} + {n} keys", c.to_hex()),
                            (None, n) => format!("{n} keys"),
                        }),
                    p.bindings
                        .as_ref()
                        .map_or(0, n2_settings::BindingSet::len)
                        .to_string(),
                ]);
                for w in &l.warnings {
                    notes.push(format!("{}: {w}", p.name));
                }
            }
            ProfileEntry::Broken { name, why } => {
                let mut row = vec![String::new(), name.clone(), "unreadable".to_string()];
                row.resize(9, dash());
                t.push(row);
                notes.push(format!("{name}: unreadable: {why}"));
            }
        }
    }
    let mut out = Out::one(t);
    out.notes("profile notes", &notes);
    out
}

fn load(name: &str) -> Result<(Profile, Vec<String>)> {
    let store = ProfileStore::default_dir();
    match store.load(name) {
        Ok(l) => Ok((l.profile, l.warnings)),
        Err(e) if !store.exists(name) => {
            let names = store.list();
            match nearest(name, names.iter().map(String::as_str)) {
                Some(near) => bail!(ErrorKind::NotFound(Subject::Profile).error(format!(
                    "no profile named '{name}' (did you mean '{near}'?)"
                ))),
                None => Err(e),
            }
        }
        Err(e) => Err(e),
    }
}

/// `a.b.c = value` rows of a TOML table, depth first.
fn flatten(prefix: &str, table: &toml::Table, rows: &mut Vec<(String, String)>) {
    for (k, v) in table {
        let key = if prefix.is_empty() {
            k.clone()
        } else {
            format!("{prefix}.{k}")
        };
        match v {
            toml::Value::Table(t) => flatten(&key, t, rows),
            toml::Value::String(text) => rows.push((key, text.clone())),
            other => rows.push((key, other.to_string())),
        }
    }
}

fn show(name: &str) -> Result<Out> {
    let (p, warnings) = load(name)?;
    let text = migrate::render(&p)?;
    let mut t = Table::fields(format!("profile {}", p.name));
    match toml::from_str::<toml::Table>(&text) {
        Ok(doc) => {
            let mut rows = Vec::new();
            flatten("", &doc, &mut rows);
            for (k, v) in rows {
                t.push([k, v]);
            }
        }
        Err(_) => {
            for l in text.trim_end().lines() {
                t.push([String::new(), l.to_string()]);
            }
        }
    }
    let mut out = Out::one(t);
    out.notes("profile warnings", &warnings);
    Ok(out)
}

/// Every capability: a profile may touch any of them, so any device that can do something fits.
const ANY: &[Capability] = &Capability::ALL;

fn one_device(ctx: &Ctx<'_>) -> Result<Device> {
    ctx.reg.resolve(ctx.pid, Need::AnyOf(ANY), Intent::Write)
}

fn apply(
    ctx: &Ctx<'_>,
    name: &str,
    volatile: bool,
    persist: bool,
    allow_unverified: bool,
) -> Result<Out> {
    let (mut p, warnings) = load(name)?;
    if persist {
        p.persist = true;
    }
    if volatile {
        p.persist = false;
    }
    let d = one_device(ctx)?;
    let opts = ApplyOptions {
        allow_unverified,
        backup_dir: Some(n2_fs::paths::backups_dir()),
    };
    let report = p.apply(&d, &opts)?;
    if !report.applied.is_empty() {
        let _ = set_active(&p.name);
    }
    let mut t = Table::new(&["RESULT", "DETAIL"]).title(format!(
        "profile {} -> {} ({})",
        p.name,
        d.def.name,
        store_name(p.persist)
    ));
    for a in &report.applied {
        t.push(["applied", a.as_str()]);
    }
    for (field, why) in &report.skipped {
        t.push(["skipped".to_string(), format!("{field}: {why}")]);
    }
    if report.applied.is_empty() && report.skipped.is_empty() {
        t.push(["nothing", "nothing to apply"]);
    }
    for (slot, b) in &report.backups {
        t.push([
            "backup".to_string(),
            format!("{slot} button table backed up to {}", b.display()),
        ]);
    }
    t.push([
        "complete".to_string(),
        if report.is_complete() {
            "yes".to_string()
        } else {
            format!("no: {} skipped", report.skipped.len())
        },
    ]);
    let mut out = Out::one(t);
    out.notes("profile warnings", &warnings);
    out.notes(
        "notes",
        &crate::cmd::bind::onboard_notes(&report.button_slots),
    );
    Ok(out)
}

/// Read the device's settings on `store`'s plane into a profile (n2-settings owns what is
/// captured), with notes on anything that could not be.
pub fn capture(d: &Device, name: &str, store: Store) -> (Profile, Vec<String>) {
    let loaded = Profile::capture(d, name, store);
    let mut notes = loaded.warnings;
    if d.def.lighting.is_some() {
        notes.push("lighting is write-only: the device cannot report its colours; add one with `look NAME`".to_string());
    }
    (loaded.profile, notes)
}

fn save(ctx: &Ctx<'_>, name: &str, look: Option<&str>, persist: bool) -> Result<Out> {
    if let Some(why) = name_conflict(name) {
        bail!("cannot save profile '{name}': {why}");
    }
    let d = one_device(ctx)?;
    let store = Store::from_persist(persist);
    let (mut p, mut notes) = capture(&d, name, store);
    notes.push(if persist {
        "captured the onboard settings (what the device keeps across a replug)".to_string()
    } else {
        "captured the live session settings; add `persist` to capture the onboard ones".to_string()
    });
    if let Some(l) = look {
        p.look = Some(crate::cmd::light::load_look(l)?);
    }
    if p.is_empty() {
        bail!("{} reported nothing to save", d.def.name);
    }
    let store = ProfileStore::default_dir();
    let replaced = store.exists(name);
    let path = store.save(&p)?;
    if replaced {
        notes.push(format!("replaced the existing profile '{name}'"));
    }
    let mut t = Table::fields("saved profile");
    t.push(["profile".to_string(), name.to_string()]);
    t.push(["device".to_string(), d.def.name]);
    t.push([
        "store".to_string(),
        if persist {
            "captured onboard"
        } else {
            "captured live session"
        }
        .to_string(),
    ]);
    let summary = p.summary();
    let parts: Vec<&str> = summary.split(", ").collect();
    t.push(["summary".to_string(), list_block(&parts, 44)]);
    t.push(["path".to_string(), path.display().to_string()]);
    t.push([
        "replaced".to_string(),
        if replaced { "yes" } else { "no" }.to_string(),
    ]);
    let mut out = Out::one(t);
    out.notes("notes", &notes);
    Ok(out)
}

fn delete(name: &str) -> Result<Out> {
    Profile::delete(name)?;
    let mut t = Table::new(&["PROFILE", "RESULT"]).title("delete profile");
    t.push([name, "deleted"]);
    Ok(Out::one(t))
}

fn diff(ctx: &Ctx<'_>, a: &str, b: Option<&str>) -> Result<Out> {
    let (pa, _) = load(a)?;
    let (pb, label) = match b {
        Some(n) => (load(n)?.0, n),
        // Compare against the plane the profile targets.
        None => (
            capture(&one_device(ctx)?, "device", pa.store()).0,
            "the device",
        ),
    };
    let changes = pa.diff(&pb);
    let mut t = Table::new(&["FIELD", "FROM", "TO"])
        .title(format!("'{a}' -> {label}"))
        .when_empty(format!(
            "no differences: '{a}' and {label} do the same thing"
        ));
    for c in &changes {
        t.push([
            c.field.as_str(),
            c.from.as_deref().unwrap_or("(unset)"),
            c.to.as_deref().unwrap_or("(unset)"),
        ]);
    }
    Ok(Out::one(t))
}

fn backup(ctx: &Ctx<'_>) -> Result<Out> {
    let dir = n2_fs::paths::backups_dir();
    let all = ctx.reg.candidates(ctx.pid, Need::AnyOf(ANY))?;
    if all.is_empty() {
        bail!(
            ErrorKind::NotConnected
                .error("no recognized Razer device connected that supports anything to back up")
        );
    }
    let now = now_unix();
    let mut t = Table::new(&["DEVICE", "PID", "SETTINGS", "BUTTONS"]).title("backups");
    let mut notes = Vec::new();
    for c in &all {
        let d = c.open()?;
        let (snapshot, device_notes) = capture(
            &d,
            &format!("backup-{}-{now}", pid_hex(d.pid)),
            Store::Volatile,
        );
        std::fs::create_dir_all(&dir).with_context(|| format!("creating {}", dir.display()))?;
        let settings_path = dir.join(format!("settings-{}-{now}.toml", pid_hex(d.pid)));
        n2_fs::atomic_write(&settings_path, migrate::render(&snapshot)?.as_bytes())
            .with_context(|| format!("writing {}", settings_path.display()))?;
        // The live profile, and the onboard slot a persisted write would change, when the
        // device has one; an onboard slot that cannot be resolved is a note, not a failure.
        let mut button_paths = Vec::new();
        if !d.def.buttons.is_empty() {
            let mut slots = vec![ButtonSlot::Direct];
            if d.def.onboard_profiles > 0 {
                match n2_device::read::button_persist_slot(&d) {
                    Ok(s) => slots.push(s),
                    Err(e) => notes.push(format!(
                        "{}: onboard buttons not backed up ({e:#})",
                        d.def.name
                    )),
                }
            }
            for slot in slots {
                let path = Backup::capture(&d, slot, now)?.save_in(&dir)?;
                button_paths.push(path.display().to_string());
            }
        }
        t.push([
            d.def.name.clone(),
            pid_hex(d.pid),
            settings_path.display().to_string(),
            if button_paths.is_empty() {
                "-".to_string()
            } else {
                button_paths.join("\n")
            },
        ]);
        notes.extend(
            device_notes
                .into_iter()
                .map(|n| format!("{}: {n}", d.def.name)),
        );
    }
    let mut out = Out::one(t);
    out.notes("notes", &notes);
    Ok(out)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn list_of_an_empty_store_says_so() {
        let _l = n2_testkit::lock();
        let tmp = crate::testing::TempDir::new("plist");
        let _pin = n2_fs::RunDirPin::to(tmp.path());
        let s = list().ascii();
        assert!(s.contains("| no saved profiles |"), "{s}");
        assert!(s.contains("| ACTIVE") && s.contains("| BINDS |"), "{s}");
    }

    #[test]
    fn show_diff_and_delete_on_saved_profiles() {
        let _l = n2_testkit::lock();
        let tmp = crate::testing::TempDir::new("pshow");
        let _pin = n2_fs::RunDirPin::to(tmp.path());
        let mut a = Profile::new("alpha");
        a.dpi = Some(800);
        a.dpi_stages = vec![400, 800];
        a.polling_hz = Some(1000);
        let mut b = Profile::new("beta");
        b.dpi = Some(1600);
        b.dpi_stages = vec![400, 800];
        b.brightness = Some(40);
        a.save().unwrap();
        b.save().unwrap();

        let l = list().ascii();
        assert!(l.contains("alpha") && l.contains("beta"), "{l}");
        assert!(
            crate::testing::has_row(
                &l,
                &[
                    "",
                    "alpha",
                    "session only",
                    "800",
                    "400/800",
                    "1000 Hz",
                    "-",
                    "-",
                    "0"
                ]
            ),
            "{l}"
        );

        let s = show("alpha").unwrap().ascii();
        assert!(s.contains("| dpi") && s.contains("800"), "{s}");
        assert!(s.contains("polling_hz") && s.contains("1000"), "{s}");

        let ctx_reg = n2_device::Registry::default();
        let ctx = Ctx {
            reg: &ctx_reg,
            pid: None,
        };
        let d = diff(&ctx, "alpha", Some("beta")).unwrap().ascii();
        for field in ["dpi", "polling_hz", "brightness"] {
            assert!(d.contains(&format!("| {field}")), "{field}: {d}");
        }
        assert!(d.contains("(unset)"), "{d}");
        let same = diff(&ctx, "alpha", Some("alpha")).unwrap().ascii();
        assert!(same.contains("no differences"), "{same}");

        assert!(delete("alpha").is_ok());
        let e = show("alpha").unwrap_err();
        assert_eq!(
            n2_data::kind_of(&e),
            Some(ErrorKind::NotFound(Subject::Profile))
        );
        assert!(delete("alpha").is_err());
    }

    #[test]
    fn flatten_joins_nested_keys() {
        let doc: toml::Table =
            toml::from_str("a = 1\n[b]\nc = \"x\"\n[b.d]\ne = [1, 2]\n").unwrap();
        let mut rows = Vec::new();
        flatten("", &doc, &mut rows);
        assert_eq!(
            rows,
            vec![
                ("a".to_string(), "1".to_string()),
                ("b.c".to_string(), "x".to_string()),
                ("b.d.e".to_string(), "[1, 2]".to_string()),
            ]
        );
    }
}
