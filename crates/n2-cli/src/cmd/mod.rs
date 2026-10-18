//! One module per command group. Each command returns an [`Out`](crate::out::Out); `main` prints.

pub mod battery;
pub mod bind;
pub mod brightness;
pub mod device;
pub mod dpi;
pub mod light;
pub mod overview;
pub mod polling;
pub mod profile;
pub mod setup;

use crate::cli::{Action, BindCmd, Cmd, DpiCmd, LightCmd, LookCmd, Parsed, ProfileCmd};
use crate::help;
use crate::out::Out;
use crate::table::Table;
use anyhow::Result;
use n2_data::Store;
use n2_device::Registry;

/// What every command shares: the device registry and the `--pid` choice.
pub struct Ctx<'a> {
    pub reg: &'a Registry,
    pub pid: Option<u16>,
}

/// Onboard-only: writes land in the device's memory unless `--volatile` asks for session only.
#[must_use]
pub fn store_for(volatile: bool) -> Store {
    Store::from_persist(!volatile)
}

/// Where a write lands, for table titles.
#[must_use]
pub fn store_label(volatile: bool) -> &'static str {
    if volatile { "session only" } else { "onboard" }
}

/// Run one parsed command.
pub fn dispatch(cmd: Option<Cmd>, ctx: &Ctx<'_>) -> Result<Out> {
    let Some(cmd) = cmd else {
        return Ok(overview::run(ctx));
    };
    let next = next_for(&cmd);
    let mut out = run_cmd(cmd, ctx)?;
    if let Some(t) = next {
        out.push(t);
    }
    Ok(out)
}

/// The "next" table for a command: where to go from its view, or the follow-up to a change.
#[must_use]
pub fn next_for(cmd: &Cmd) -> Option<Table> {
    let view = |g: &str, prefix: &str| help::group(g).map(|g| help::group_next(g, prefix));
    let after = |g: &str, path: &str, extra: &[(&str, &str)]| {
        help::group(g).map(|g| help::follow_up(g, path, extra))
    };
    match cmd {
        Cmd::Info => view("info", ""),
        Cmd::Discover => view("discover", ""),
        Cmd::Battery => view("battery", ""),
        Cmd::Adopt(_) => after("adopt", "", &[]),
        Cmd::Dpi(a) => match &a.action {
            None if a.value.is_none() => view("dpi", ""),
            None => after("dpi", "", &[]),
            Some(DpiCmd::Stages { values, .. }) if values.is_empty() => view("dpi", "stages"),
            Some(DpiCmd::Stages { .. }) => after("dpi", "stages", &[]),
        },
        Cmd::Polling { hz: None } => view("polling", ""),
        Cmd::Polling { .. } => after("polling", "", &[]),
        Cmd::Brightness { pct: None, .. } => view("brightness", ""),
        Cmd::Brightness { .. } => after("brightness", "", &[]),
        Cmd::Light { action } => match action {
            None | Some(LightCmd::Show) => view("light", ""),
            Some(LightCmd::Static { .. } | LightCmd::Keys { .. }) => after("light", "", &[]),
            Some(LightCmd::Look { action }) => match action {
                None | Some(LookCmd::List | LookCmd::Show { .. }) => view("light", "look"),
                Some(LookCmd::Apply { .. }) => after("light", "", &[]),
                Some(LookCmd::Save { .. } | LookCmd::Delete { .. }) => after("light", "look", &[]),
            },
        },
        Cmd::Bind { action } => match action {
            None | Some(BindCmd::List { .. }) => view("bind", ""),
            Some(BindCmd::Set { .. } | BindCmd::Clear { .. }) => after("bind", "", &[]),
        },
        Cmd::Profile { action } => match action {
            None | Some(ProfileCmd::List | ProfileCmd::Show { .. } | ProfileCmd::Diff { .. }) => {
                view("profile", "")
            }
            Some(ProfileCmd::Apply { .. }) => after(
                "profile",
                "",
                &[("neuron2 info", "see the device's settings now")],
            ),
            Some(ProfileCmd::Save { .. } | ProfileCmd::Delete { .. } | ProfileCmd::Backup) => {
                after("profile", "", &[])
            }
        },
        Cmd::Setup(_) => view("setup", ""),
        Cmd::Catalogue { .. } => view("catalogue", ""),
    }
}

fn run_cmd(cmd: Cmd, ctx: &Ctx<'_>) -> Result<Out> {
    match cmd {
        Cmd::Info => device::info(ctx),
        Cmd::Discover => device::discover(ctx),
        Cmd::Adopt(a) => device::adopt(ctx, a.dry_run),
        Cmd::Battery => battery::run(ctx),
        Cmd::Dpi(a) => dpi::run(ctx, a),
        Cmd::Polling { hz } => polling::run(ctx, hz),
        Cmd::Brightness { pct, volatile } => brightness::run(ctx, pct, volatile),
        Cmd::Light { action } => light::run(ctx, action),
        Cmd::Bind { action } => bind::run(ctx, action),
        Cmd::Profile { action } => profile::run(ctx, action),
        Cmd::Setup(a) => setup::run(ctx, a.adopt),
        Cmd::Catalogue { topic } => Ok(crate::spec::catalogue(topic)),
    }
}

/// Run a parsed command line: help needs no device; everything else sets the `safe` gate and runs
/// against `reg` (the one place where `safe` and `on <pid>` take effect).
pub fn run_parsed(parsed: Parsed, reg: &Registry) -> Result<Out> {
    match parsed.action {
        Action::Help(g) => Ok(crate::help::help_for(g)),
        Action::Run(cmd) => {
            n2_device::set_writes_paused(parsed.globals.safe);
            dispatch(
                cmd,
                &Ctx {
                    reg,
                    pid: parsed.globals.pid,
                },
            )
        }
    }
}
