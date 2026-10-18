//! `profile`: named bundles of onboard settings, saved in the run root and written to the device
//! as one. Capture, diff and backup read the device; apply writes through the gate.

use crate::cli::ProfileCmd;
use crate::cmd::Ctx;
use crate::out::{Out, add_line, pid_hex};
use crate::tips::nearest;
use anyhow::{Context, Result, bail};
use n2_data::{ButtonSlot, Capability, ErrorKind, Store, Subject};
use n2_device::Device;
use n2_device::{Intent, Need};
use n2_settings::{
    ApplyOptions, Profile, ProfileEntry, ProfileStore, active, name_conflict,
    profile::backup::Backup, profile::backup::now_unix, profile::migrate, set_active,
};
use serde_json::{Value, json};

pub fn run(ctx: &Ctx<'_>, action: ProfileCmd) -> Result<Out> {
    match action {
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

fn list() -> Out {
    let store = ProfileStore::default_dir();
    let act = active();
    let mut rows = Vec::new();
    let mut broken = Vec::new();
    let mut lines = Vec::new();
    for e in store.entries() {
        match e {
            ProfileEntry::Ok(l) => {
                let is_active = act.as_deref().is_some_and(|a| {
                    ProfileStore::file_key(a) == ProfileStore::file_key(&l.profile.name)
                });
                lines.push(format!(
                    "{} {}  {}",
                    if is_active { "*" } else { " " },
                    l.profile.name,
                    l.profile.summary()
                ));
                rows.push(json!({
                    "name": l.profile.name,
                    "summary": l.profile.summary(),
                    "persist": l.profile.persist,
                    "active": is_active,
                    "warnings": l.warnings,
                }));
            }
            ProfileEntry::Broken { name, why } => {
                lines.push(format!("  {name}  (unreadable: {why})"));
                broken.push(json!({ "name": name, "error": why }));
            }
        }
    }
    if lines.is_empty() {
        lines.push("no saved profiles".to_string());
    }
    Out::new(
        json!({ "profiles": rows, "unreadable": broken, "active": act }),
        lines.join("\n"),
    )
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

fn show(name: &str) -> Result<Out> {
    let (p, warnings) = load(name)?;
    let toml = migrate::render(&p)?;
    let mut text = toml.trim_end().to_string();
    for w in &warnings {
        add_line(&mut text, &format!("warning: {w}"));
    }
    Ok(Out::new(
        json!({ "profile": serde_json::to_value(&p).context("rendering the profile")?, "summary": p.summary(), "warnings": warnings }),
        text,
    ))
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
    let mut lines = vec![format!(
        "{} -> {} ({})",
        p.name,
        d.def.name,
        if p.persist { "onboard" } else { "session only" }
    )];
    lines.push(report.to_string());
    if let Some(b) = &report.backup {
        lines.push(format!("button table backed up to {}", b.display()));
    }
    for w in &warnings {
        lines.push(format!("warning: {w}"));
    }
    let skipped: Vec<Value> = report
        .skipped
        .iter()
        .map(|(f, why)| json!({ "field": f, "reason": why }))
        .collect();
    Ok(Out::new(
        json!({
            "profile": p.name,
            "device": d.def.name,
            "pid": pid_hex(d.pid),
            "persist": p.persist,
            "applied": report.applied,
            "skipped": skipped,
            "backup": report.backup.as_ref().map(|b| b.display().to_string()),
            "complete": report.is_complete(),
            "warnings": warnings,
        }),
        lines.join("\n"),
    ))
}

/// Read the device's settings on `store`'s plane into a profile (n2-settings owns what is
/// captured), with notes on anything that could not be.
pub fn capture(d: &Device, name: &str, store: Store) -> (Profile, Vec<String>) {
    let loaded = Profile::capture(d, name, store);
    let mut notes = loaded.warnings;
    if d.def.lighting.is_some() {
        notes.push("lighting is write-only: the device cannot report its colours; add one with --look NAME".to_string());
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
        "captured the live session settings; pass --persist to capture the onboard ones".to_string()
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
    let mut lines = vec![
        format!(
            "saved profile '{name}' from {} -> {}",
            d.def.name,
            path.display()
        ),
        format!("  {}", p.summary()),
    ];
    for n in &notes {
        lines.push(format!("note: {n}"));
    }
    Ok(Out::new(
        json!({ "saved": name, "path": path.display().to_string(), "summary": p.summary(), "notes": notes, "replaced": replaced }),
        lines.join("\n"),
    ))
}

fn delete(name: &str) -> Result<Out> {
    Profile::delete(name)?;
    Ok(Out::new(
        json!({ "deleted": name }),
        format!("deleted profile '{name}'"),
    ))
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
    let rows: Vec<Value> = changes
        .iter()
        .map(|c| json!({ "field": c.field, "from": c.from, "to": c.to }))
        .collect();
    let text = if changes.is_empty() {
        format!("'{a}' and {label} do the same thing")
    } else {
        let mut t = format!("'{a}' -> {label}:");
        for c in &changes {
            add_line(&mut t, &format!("  {c}"));
        }
        t
    };
    Ok(Out::new(
        json!({ "from": a, "to": label, "identical": changes.is_empty(), "changes": rows }),
        text,
    ))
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
    let mut rows = Vec::new();
    let mut lines = Vec::new();
    for c in &all {
        let d = c.open()?;
        let (snapshot, notes) = capture(
            &d,
            &format!("backup-{}-{now}", pid_hex(d.pid)),
            Store::Volatile,
        );
        std::fs::create_dir_all(&dir).with_context(|| format!("creating {}", dir.display()))?;
        let settings_path = dir.join(format!("settings-{}-{now}.toml", pid_hex(d.pid)));
        n2_fs::atomic_write(&settings_path, migrate::render(&snapshot)?.as_bytes())
            .with_context(|| format!("writing {}", settings_path.display()))?;
        let buttons_path = if d.def.buttons.is_empty() {
            None
        } else {
            Some(Backup::capture(&d, ButtonSlot::Direct, now)?.save_in(&dir)?)
        };
        lines.push(format!(
            "{}: settings -> {}",
            d.def.name,
            settings_path.display()
        ));
        if let Some(b) = &buttons_path {
            lines.push(format!("  button table -> {}", b.display()));
        }
        for n in &notes {
            lines.push(format!("  note: {n}"));
        }
        rows.push(json!({
            "device": d.def.name,
            "pid": pid_hex(d.pid),
            "settings": settings_path.display().to_string(),
            "buttons": buttons_path.map(|b| b.display().to_string()),
            "notes": notes,
        }));
    }
    Ok(Out::new(json!({ "backups": rows }), lines.join("\n")))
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
        let o = list();
        assert_eq!(o.text, "no saved profiles");
        assert_eq!(o.json["profiles"], json!([]));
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

        let l = list();
        assert_eq!(l.json["profiles"].as_array().unwrap().len(), 2);
        assert!(
            l.text.contains("alpha") && l.text.contains("dpi 800"),
            "{}",
            l.text
        );

        let s = show("alpha").unwrap();
        assert_eq!(s.json["profile"]["dpi"], 800);
        assert_eq!(s.json["profile"]["polling_hz"], 1000);
        assert!(s.text.contains("dpi = 800"), "{}", s.text);

        let ctx_reg = n2_device::Registry::default();
        let d = diff(
            &Ctx {
                reg: &ctx_reg,
                pid: None,
            },
            "alpha",
            Some("beta"),
        )
        .unwrap();
        assert_eq!(d.json["identical"], false);
        let fields: Vec<&str> = d.json["changes"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| c["field"].as_str().unwrap())
            .collect();
        assert_eq!(fields, vec!["dpi", "polling_hz", "brightness"]);
        let same = diff(
            &Ctx {
                reg: &ctx_reg,
                pid: None,
            },
            "alpha",
            Some("alpha"),
        )
        .unwrap();
        assert_eq!(same.json["identical"], true);

        assert!(delete("alpha").is_ok());
        let e = show("alpha").unwrap_err();
        assert_eq!(
            n2_data::kind_of(&e),
            Some(ErrorKind::NotFound(Subject::Profile))
        );
        assert!(delete("alpha").is_err());
    }
}
