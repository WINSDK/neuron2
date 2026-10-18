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

use crate::cli::Cmd;
use crate::out::Out;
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
    match cmd {
        Cmd::List => device::list(ctx),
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
