//! The command-line grammar (clap). Parsing only: no device or file is touched here.

use crate::spec::{self, Topic};
use clap::{Args, Parser, Subcommand};
use n2_device::writes::payload::{DPI_MAX, DPI_MIN, MAX_DPI_STAGES};
use n2_settings::Button;

/// The DPI range the writer accepts, as a clap range.
fn dpi_range() -> std::ops::RangeInclusive<i64> {
    i64::from(DPI_MIN)..=i64::from(DPI_MAX)
}

fn pid_arg(s: &str) -> Result<u16, String> {
    spec::parse_pid(s).map_err(|e| e.to_string())
}

fn button_arg(s: &str) -> Result<Button, String> {
    spec::parse_button(s).map_err(|e| e.to_string())
}

#[derive(Parser)]
#[command(
    name = "neuron2",
    version,
    about = "Onboard configuration for Razer devices: DPI, polling, lighting and button binds, kept in the device"
)]
pub struct Cli {
    /// read-only: refuse every device write
    #[arg(long, global = true)]
    pub safe: bool,
    /// act on the device with this pid (hex) when several are connected
    #[arg(long, global = true, value_name = "PID", value_parser = pid_arg)]
    pub pid: Option<u16>,
    /// with no command: an overview of the connected devices and the available commands
    #[command(subcommand)]
    pub cmd: Option<Cmd>,
}

#[derive(Subcommand)]
pub enum Cmd {
    /// List connected, recognized Razer devices
    List,
    /// Show a device's firmware, mode, DPI, polling, brightness and battery
    Info,
    /// List every Razer control pipe, recognized or not (read-only)
    Discover,
    /// Learn unknown Razer devices into devices/auto/
    Adopt(AdoptArgs),
    /// Show battery level and charging state
    Battery,
    /// DPI: show or set the active DPI, or manage the stage list
    Dpi(DpiArgs),
    /// Polling rate in Hz: show or set
    Polling {
        /// 125, 250, 500, 1000 (and 2000, 4000, 8000 on hi-res devices); omit to read
        hz: Option<u32>,
    },
    /// Lighting brightness: show or set
    Brightness {
        /// 0 to 100; omit to read
        #[arg(value_parser = clap::value_parser!(u8).range(0..=100))]
        pct: Option<u8>,
        /// session only: do not write to onboard memory
        #[arg(long)]
        volatile: bool,
    },
    /// Lighting: static colour, saved looks, per-key maps
    Light {
        #[command(subcommand)]
        action: Option<LightCmd>,
    },
    /// Button binds: list, set, clear
    Bind {
        #[command(subcommand)]
        action: Option<BindCmd>,
    },
    /// Profiles: named bundles of onboard settings
    Profile {
        #[command(subcommand)]
        action: Option<ProfileCmd>,
    },
    /// Check the data directory and connected hardware; prepare first use
    Setup(SetupArgs),
    /// List the names the command line understands (keys, colours, ...)
    Catalogue {
        #[arg(value_enum)]
        topic: Option<Topic>,
    },
}

#[derive(Args)]
pub struct AdoptArgs {
    /// print what would be written instead of writing devices/auto/<pid>.toml
    #[arg(long)]
    pub dry_run: bool,
}

#[derive(Args)]
#[command(args_conflicts_with_subcommands = true)]
pub struct DpiArgs {
    /// DPI to set, 100 to 45000; omit to read
    #[arg(value_parser = clap::value_parser!(u16).range(dpi_range()))]
    pub value: Option<u16>,
    /// vertical DPI when it differs from the horizontal one
    #[arg(long, value_parser = clap::value_parser!(u16).range(dpi_range()))]
    pub y: Option<u16>,
    /// session only: do not write to onboard memory
    #[arg(long)]
    pub volatile: bool,
    #[command(subcommand)]
    pub action: Option<DpiCmd>,
}

#[derive(Subcommand)]
pub enum DpiCmd {
    /// The stage list (what the DPI button cycles): show, or replace with the values given
    Stages {
        /// 1 to 5 DPI values; omit to read
        #[arg(value_parser = clap::value_parser!(u16).range(dpi_range()), num_args = 0..=MAX_DPI_STAGES)]
        values: Vec<u16>,
        /// which stage is active, counting from 1
        #[arg(long, default_value_t = 1)]
        active: u8,
        /// session only: do not write to onboard memory
        #[arg(long)]
        volatile: bool,
    },
}

#[derive(Subcommand)]
pub enum LightCmd {
    /// Describe the device's lighting
    Show,
    /// Paint the whole device one colour
    Static {
        /// hex like ff8000 or #f80, or a name (see `catalogue colours`)
        colour: String,
        #[arg(long)]
        volatile: bool,
    },
    /// Paint individual keys: INDEX=COLOUR pairs
    Keys {
        /// LED index = colour, like 12=ff0000 (index is row * cols + col)
        #[arg(required = true)]
        assigns: Vec<String>,
        /// colour for every key not listed
        #[arg(long)]
        base: Option<String>,
        #[arg(long)]
        volatile: bool,
    },
    /// Saved looks
    Look {
        #[command(subcommand)]
        action: Option<LookCmd>,
    },
}

#[derive(Subcommand)]
pub enum LookCmd {
    /// List saved looks
    List,
    /// Show one look
    Show { name: String },
    /// Save a look: a whole-device colour, per-key entries, or both
    Save {
        name: String,
        /// whole-device colour
        #[arg(long)]
        colour: Option<String>,
        /// per-key entry INDEX=COLOUR (repeatable)
        #[arg(long = "key", value_name = "INDEX=COLOUR")]
        keys: Vec<String>,
    },
    /// Delete a saved look
    Delete { name: String },
    /// Paint a saved look onto the device
    Apply {
        name: String,
        #[arg(long)]
        volatile: bool,
    },
}

#[derive(Subcommand)]
pub enum BindCmd {
    /// Show each button's current function as stored in the device
    List {
        /// profile to read: 0 is the live profile, 1 to 5 the onboard slots
        #[arg(long, default_value_t = 0, value_parser = clap::value_parser!(u8).range(0..=5))]
        slot: u8,
    },
    /// Bind a button to a key, mouse button or DPI step
    Set {
        /// button id: a number, or hex like 0x4b (see `bind list`)
        #[arg(value_parser = button_arg)]
        button: Button,
        /// key:ctrl+s, mouse:back, dpi:cycle (a bare ctrl+s is a key)
        output: String,
        /// ask the writer to store it onboard (the button-store protocol is not hardware-proven)
        #[arg(long)]
        persist: bool,
        /// write mouse and DPI-step binds too, though their encodings are not hardware-verified
        #[arg(long)]
        allow_unverified: bool,
    },
    /// Put a button (or every button) back to its factory function
    Clear {
        #[arg(value_parser = button_arg, required_unless_present = "all")]
        button: Option<Button>,
        /// every button the definition lists
        #[arg(long, conflicts_with = "button")]
        all: bool,
        /// ask the writer to store it onboard (the button-store protocol is not hardware-proven)
        #[arg(long)]
        persist: bool,
    },
}

#[derive(Subcommand)]
pub enum ProfileCmd {
    /// List saved profiles
    List,
    /// Show one profile
    Show { name: String },
    /// Write a profile to the device
    Apply {
        name: String,
        /// session only, whatever the profile says
        #[arg(long, conflicts_with = "persist")]
        volatile: bool,
        /// flash to onboard memory, whatever the profile says
        #[arg(long)]
        persist: bool,
        /// write mouse and DPI-step binds too, though their encodings are not hardware-verified
        #[arg(long)]
        allow_unverified: bool,
    },
    /// Capture the device's current settings as a profile
    Save {
        name: String,
        /// also record this saved look
        #[arg(long)]
        look: Option<String>,
        /// capture the onboard settings (not the live ones) and flash them when applied
        #[arg(long)]
        persist: bool,
    },
    /// Delete a saved profile
    Delete { name: String },
    /// Compare two profiles, or one profile against the device
    Diff {
        a: String,
        /// second profile; omit to compare against the connected device
        b: Option<String>,
    },
    /// Write a timestamped snapshot of the device's settings to the backups directory
    Backup,
}

#[derive(Args)]
pub struct SetupArgs {
    /// learn unknown connected devices as part of setup
    #[arg(long)]
    pub adopt: bool,
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use clap::CommandFactory as _;

    fn parse(args: &[&str]) -> Result<Cli, clap::Error> {
        Cli::try_parse_from(std::iter::once("neuron2").chain(args.iter().copied()))
    }

    #[test]
    fn grammar_is_internally_consistent() {
        Cli::command().debug_assert();
    }

    #[test]
    fn every_visible_command_has_a_one_line_about() {
        for s in Cli::command().get_subcommands() {
            let about = s.get_about().map(ToString::to_string).unwrap_or_default();
            assert!(
                !about.is_empty() && !about.contains('\n') && about.chars().count() <= 80,
                "{}: {about:?}",
                s.get_name()
            );
        }
    }

    #[test]
    fn global_flags_work_before_and_after_the_command() {
        let c = parse(&["--safe", "--pid", "00a8", "list"]).unwrap();
        assert!(c.safe);
        assert_eq!(c.pid, Some(0xa8));
        let c = parse(&["list", "--safe", "--pid", "0xA8"]).unwrap();
        assert!(c.safe);
        assert_eq!(c.pid, Some(0xa8));
        assert!(parse(&["list", "--pid", "zz"]).is_err());
        assert!(parse(&["--json", "list"]).is_err(), "--json is gone");
    }

    #[test]
    fn bare_invocation_and_bare_groups_parse() {
        assert!(parse(&[]).unwrap().cmd.is_none());
        let Some(Cmd::Bind { action: None }) = parse(&["bind"]).unwrap().cmd else {
            panic!()
        };
        let Some(Cmd::Profile { action: None }) = parse(&["profile"]).unwrap().cmd else {
            panic!()
        };
        let Some(Cmd::Light {
            action: Some(LightCmd::Look { action: None }),
        }) = parse(&["light", "look"]).unwrap().cmd
        else {
            panic!()
        };
    }

    #[test]
    fn dpi_forms() {
        let Cmd::Dpi(a) = parse(&["dpi"]).unwrap().cmd.unwrap() else {
            panic!()
        };
        assert!(a.value.is_none() && a.action.is_none());
        let Cmd::Dpi(a) = parse(&["dpi", "1600", "--y", "800", "--volatile"])
            .unwrap()
            .cmd
            .unwrap()
        else {
            panic!()
        };
        assert_eq!((a.value, a.y, a.volatile), (Some(1600), Some(800), true));
        let Cmd::Dpi(a) = parse(&["dpi", "stages", "400", "800", "1600", "--active", "2"])
            .unwrap()
            .cmd
            .unwrap()
        else {
            panic!()
        };
        let Some(DpiCmd::Stages {
            values,
            active,
            volatile,
        }) = a.action
        else {
            panic!()
        };
        assert_eq!((values, active, volatile), (vec![400, 800, 1600], 2, false));
        assert!(parse(&["dpi", "50"]).is_err(), "below the floor");
        assert!(parse(&["dpi", "45001"]).is_err(), "above the ceiling");
        assert!(
            parse(&["dpi", "40000"]).is_ok(),
            "the writer's range, not a narrower one"
        );
        assert!(
            parse(&["dpi", "stages", "100", "200", "300", "400", "500", "600"]).is_err(),
            "at most 5 stages"
        );
    }

    #[test]
    fn brightness_polling_and_light() {
        assert!(parse(&["brightness", "101"]).is_err());
        let Cmd::Brightness { pct, volatile } = parse(&["brightness", "40", "--volatile"])
            .unwrap()
            .cmd
            .unwrap()
        else {
            panic!()
        };
        assert_eq!((pct, volatile), (Some(40), true));
        let Cmd::Polling { hz } = parse(&["polling", "500"]).unwrap().cmd.unwrap() else {
            panic!()
        };
        assert_eq!(hz, Some(500));
        let Cmd::Light { action: None } = parse(&["light"]).unwrap().cmd.unwrap() else {
            panic!()
        };
        let Cmd::Light {
            action: Some(LightCmd::Keys { assigns, base, .. }),
        } = parse(&["light", "keys", "1=red", "2=00f", "--base", "black"])
            .unwrap()
            .cmd
            .unwrap()
        else {
            panic!()
        };
        assert_eq!((assigns.len(), base.as_deref()), (2, Some("black")));
        assert!(parse(&["light", "keys"]).is_err());
        let Cmd::Light {
            action:
                Some(LightCmd::Look {
                    action: Some(LookCmd::Save { name, colour, keys }),
                }),
        } = parse(&[
            "light", "look", "save", "warm", "--colour", "ff8000", "--key", "3=fff",
        ])
        .unwrap()
        .cmd
        .unwrap()
        else {
            panic!()
        };
        assert_eq!(
            (name.as_str(), colour.as_deref(), keys),
            ("warm", Some("ff8000"), vec!["3=fff".to_string()])
        );
    }

    #[test]
    fn bind_and_profile_forms() {
        let Cmd::Bind {
            action:
                Some(BindCmd::Set {
                    button,
                    output,
                    persist,
                    allow_unverified,
                }),
        } = parse(&["bind", "set", "0x4b", "key:ctrl+s"])
            .unwrap()
            .cmd
            .unwrap()
        else {
            panic!()
        };
        assert_eq!(
            (button, output.as_str(), persist, allow_unverified),
            (Button(0x4b), "key:ctrl+s", false, false)
        );
        assert!(parse(&["bind", "set", "999", "a"]).is_err());
        assert!(
            parse(&["bind", "clear"]).is_err(),
            "needs a button or --all"
        );
        assert!(parse(&["bind", "clear", "5", "--all"]).is_err());
        let Cmd::Bind {
            action: Some(BindCmd::Clear { button, all, .. }),
        } = parse(&["bind", "clear", "--all"]).unwrap().cmd.unwrap()
        else {
            panic!()
        };
        assert_eq!((button, all), (None, true));
        let Cmd::Bind {
            action: Some(BindCmd::List { slot }),
        } = parse(&["bind", "list", "--slot", "2"])
            .unwrap()
            .cmd
            .unwrap()
        else {
            panic!()
        };
        assert_eq!(slot, 2);
        assert!(parse(&["bind", "list", "--slot", "6"]).is_err());
        let Cmd::Profile {
            action:
                Some(ProfileCmd::Apply {
                    name,
                    volatile,
                    persist,
                    allow_unverified,
                }),
        } = parse(&["profile", "apply", "work", "--persist"])
            .unwrap()
            .cmd
            .unwrap()
        else {
            panic!()
        };
        assert_eq!(
            (name.as_str(), volatile, persist, allow_unverified),
            ("work", false, true, false)
        );
        assert!(parse(&["profile", "apply", "work", "--persist", "--volatile"]).is_err());
        let Cmd::Profile {
            action: Some(ProfileCmd::Diff { a, b }),
        } = parse(&["profile", "diff", "a"]).unwrap().cmd.unwrap()
        else {
            panic!()
        };
        assert_eq!((a.as_str(), b), ("a", None));
    }

    #[test]
    fn removed_daemon_commands_do_not_parse() {
        for gone in [
            "run",
            "watch",
            "macro",
            "radial",
            "cast",
            "gesture",
            "trigger",
            "action",
            "pocket",
            "twin",
            "feel",
            "audio",
            "screenshot",
            "prof",
            "pads",
            "rumble",
        ] {
            assert!(parse(&[gone]).is_err(), "{gone} must not exist");
        }
    }

    #[test]
    fn catalogue_topic_is_validated() {
        let Cmd::Catalogue { topic } = parse(&["catalogue", "keys"]).unwrap().cmd.unwrap() else {
            panic!()
        };
        assert_eq!(topic, Some(Topic::Keys));
        assert!(parse(&["catalogue", "nope"]).is_err());
    }

    #[test]
    fn typos_get_a_suggestion_in_the_error() {
        let Err(e) = parse(&["batery"]) else {
            panic!("a typo must not parse")
        };
        let text = crate::tips::format_usage_error(&e);
        assert!(text.starts_with("error: "), "{text}");
        assert!(text.contains("battery"), "{text}");
        assert!(text.contains("tip:"), "{text}");
    }
}
