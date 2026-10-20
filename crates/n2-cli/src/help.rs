//! The command vocabulary: every group, its verbs, arguments and modifier words, as data. The
//! parser (`cli`) checks modifiers against it and `help` is rendered from it, so the two cannot
//! drift apart.
//!
//! Grammar: `neuron2 [group] [verb or target] [arguments...] [modifier words...]`. A group's bare
//! form shows its current state; a verb exists only for an action. `help` is the one universal verb.

use crate::out::Out;
use crate::table::Table;

/// One verb of a group. `name` may be two words (`stages set`).
#[derive(Debug)]
pub struct VerbSpec {
    pub name: &'static str,
    pub args: &'static str,
    /// Concrete arguments for a copy-pasteable command line (`1600`).
    pub example: &'static str,
    pub about: &'static str,
    /// Modifier words (besides `safe` and `on`, which always apply) this verb accepts.
    pub mods: &'static [&'static str],
    /// The verb only shows state (listed after the state-changing ones in `next`).
    pub reads: bool,
}

/// One command group.
#[derive(Debug)]
pub struct GroupSpec {
    pub name: &'static str,
    /// One line, shown in the command table.
    pub about: &'static str,
    /// What the bare form (no verb) does.
    pub bare: &'static str,
    pub bare_mods: &'static [&'static str],
    /// A word that is neither verb nor modifier but names the thing to show (`profile NAME`).
    pub target: Option<(&'static str, &'static str)>,
    /// A concrete word for the target (`work`).
    pub target_example: &'static str,
    pub verbs: &'static [VerbSpec],
    /// Valid values of the arguments.
    pub args: &'static [(&'static str, &'static str)],
    pub examples: &'static [&'static str],
}

impl GroupSpec {
    /// The verb spec for `path` (`set`, `stages set`).
    #[must_use]
    pub fn verb(&self, path: &str) -> Option<&'static VerbSpec> {
        self.verbs.iter().find(|v| v.name == path)
    }

    /// The modifier words `path` accepts; `""` is the bare form.
    #[must_use]
    pub fn mods_for(&self, path: &str) -> &'static [&'static str] {
        if path.is_empty() {
            self.bare_mods
        } else {
            self.verb(path).map_or(&[], |v| v.mods)
        }
    }

    /// The first words of every verb: what a typo can be matched against.
    #[must_use]
    pub fn verb_words(&self) -> Vec<&'static str> {
        let mut words: Vec<&str> = self
            .verbs
            .iter()
            .filter_map(|v| v.name.split(' ').next())
            .collect();
        words.dedup();
        words
    }
}

/// The modifier words: word, meaning, where it applies.
pub const MODIFIERS: [(&str, &str, &str); 7] = [
    (
        "safe",
        "read-only: every device write is refused",
        "any command",
    ),
    (
        "on PID",
        "act on the device with this pid (hex) when several are connected",
        "any command",
    ),
    (
        "volatile",
        "session only: do not write onboard memory",
        "dpi, dpi stages set, brightness, light static|keys|look apply, profile apply",
    ),
    (
        "persist",
        "store onboard (buttons: live profile + the active onboard slot, read back; replug survival unconfirmed. profiles: flash when applied)",
        "bind set|clear, profile apply|save",
    ),
    (
        "unverified",
        "also write encodings that are not hardware-verified (mouse and DPI-step binds)",
        "bind set, profile apply",
    ),
    ("dry", "show what would be written, write nothing", "adopt"),
    (
        "all",
        "print everything: do not cut tall output to the terminal height",
        "any command",
    ),
];

const V: &[&str] = &["volatile"];
const NONE: &[&str] = &[];

pub static GROUPS: [GroupSpec; 12] = [
    GroupSpec {
        name: "info",
        about: "Show a device's firmware, mode, DPI, polling, brightness and battery",
        bare: "show one device's settings and capabilities",
        bare_mods: NONE,
        target: None,
        target_example: "",
        verbs: &[],
        args: &[],
        examples: &["neuron2 info", "neuron2 info on 00a8"],
    },
    GroupSpec {
        name: "discover",
        about: "List every Razer control pipe, recognized or not (read-only)",
        bare: "list every Razer HID interface",
        bare_mods: NONE,
        target: None,
        target_example: "",
        verbs: &[],
        args: &[],
        examples: &["neuron2 discover"],
    },
    GroupSpec {
        name: "adopt",
        about: "Learn unknown Razer devices into devices/auto/",
        bare: "probe unknown control pipes and write devices/auto/<pid>.toml",
        bare_mods: &["dry"],
        target: None,
        target_example: "",
        verbs: &[],
        args: &[],
        examples: &["neuron2 adopt dry", "neuron2 adopt"],
    },
    GroupSpec {
        name: "battery",
        about: "Show battery level and charging state",
        bare: "show the battery level and charging state",
        bare_mods: NONE,
        target: None,
        target_example: "",
        verbs: &[],
        args: &[],
        examples: &["neuron2 battery"],
    },
    GroupSpec {
        name: "dpi",
        about: "DPI: read or set the active DPI and the stage list",
        bare: "show the active DPI",
        bare_mods: NONE,
        target: None,
        target_example: "",
        verbs: &[
            VerbSpec {
                name: "set",
                example: "1600",
                reads: false,
                args: "X [Y]",
                about: "set the active DPI (Y when the vertical DPI differs)",
                mods: V,
            },
            VerbSpec {
                name: "stages",
                example: "",
                reads: true,
                args: "",
                about: "show the stage list the DPI button cycles through",
                mods: NONE,
            },
            VerbSpec {
                name: "stages set",
                example: "800 1600 3200 active 2",
                reads: false,
                args: "VALUES... [active N]",
                about: "replace the stage list",
                mods: V,
            },
        ],
        args: &[
            ("X, Y, VALUES", "100 to 45000"),
            ("VALUES", "1 to 5 numbers"),
            (
                "active N",
                "which stage is active, counting from 1 (default 1)",
            ),
        ],
        examples: &[
            "neuron2 dpi",
            "neuron2 dpi set 1600",
            "neuron2 dpi 1600 800 volatile",
            "neuron2 dpi stages",
            "neuron2 dpi stages set 800 1600 3200 active 2",
        ],
    },
    GroupSpec {
        name: "polling",
        about: "Polling rate in Hz: read or set",
        bare: "show the polling rate",
        bare_mods: NONE,
        target: None,
        target_example: "",
        verbs: &[VerbSpec {
            name: "set",
            example: "1000",
            reads: false,
            args: "HZ",
            about: "set the polling rate",
            mods: NONE,
        }],
        args: &[
            ("HZ", "125, 250, 500, 1000"),
            ("HZ (hi-res devices)", "also 2000, 4000, 8000"),
        ],
        examples: &[
            "neuron2 polling",
            "neuron2 polling set 1000",
            "neuron2 polling 500",
        ],
    },
    GroupSpec {
        name: "brightness",
        about: "Lighting brightness: read or set",
        bare: "show the lighting brightness",
        bare_mods: NONE,
        target: None,
        target_example: "",
        verbs: &[VerbSpec {
            name: "set",
            example: "40",
            reads: false,
            args: "PCT",
            about: "set the brightness",
            mods: V,
        }],
        args: &[("PCT", "0 to 100")],
        examples: &[
            "neuron2 brightness",
            "neuron2 brightness set 40",
            "neuron2 brightness 40 volatile",
        ],
    },
    GroupSpec {
        name: "light",
        about: "Lighting: static colour, saved looks, per-key maps",
        bare: "describe the device's lighting",
        bare_mods: NONE,
        target: None,
        target_example: "",
        verbs: &[
            VerbSpec {
                name: "static",
                example: "ff8800",
                reads: false,
                args: "COLOUR",
                about: "paint the whole device one colour",
                mods: V,
            },
            VerbSpec {
                name: "keys",
                example: "w=red esc=blue base black",
                reads: false,
                args: "KEY=COLOUR... [base COLOUR]",
                about: "paint individual keys (volatile only; custom-frame devices)",
                mods: V,
            },
            VerbSpec {
                name: "look",
                example: "",
                reads: true,
                args: "[NAME]",
                about: "list the saved looks, or show one",
                mods: NONE,
            },
            VerbSpec {
                name: "look save",
                example: "warm colour ff8000",
                reads: false,
                args: "NAME [colour C] [key K=C]...",
                about: "save a look: a colour, per-key entries, or both",
                mods: NONE,
            },
            VerbSpec {
                name: "look delete",
                example: "warm",
                reads: false,
                args: "NAME",
                about: "delete a saved look",
                mods: NONE,
            },
            VerbSpec {
                name: "look apply",
                example: "warm",
                reads: false,
                args: "NAME",
                about: "paint a saved look onto the device",
                mods: V,
            },
        ],
        args: &[
            (
                "COLOUR",
                "hex like ff8000 or #f80, or a name (neuron2 catalogue colours)",
            ),
            (
                "KEY",
                "an LED index (row * cols + col) or a key name from the layout",
            ),
        ],
        examples: &[
            "neuron2 light",
            "neuron2 light static ff8800",
            "neuron2 light keys w=red esc=blue base black",
            "neuron2 light look save warm colour ff8000",
            "neuron2 light look apply warm",
        ],
    },
    GroupSpec {
        name: "bind",
        about: "Button binds: what each button does, set, clear",
        bare: "list each button's current function (the live profile)",
        bare_mods: NONE,
        target: None,
        target_example: "",
        verbs: &[
            VerbSpec {
                name: "slot",
                example: "2",
                reads: true,
                args: "N",
                about: "list the buttons of profile slot N (0 is live, 1 to 5 onboard)",
                mods: NONE,
            },
            VerbSpec {
                name: "set",
                example: "0x40 ctrl+s",
                reads: false,
                args: "BUTTON OUTPUT",
                about: "bind a button to a key, mouse button or DPI step",
                mods: &["persist", "unverified"],
            },
            VerbSpec {
                name: "clear",
                example: "all",
                reads: false,
                args: "BUTTON | all",
                about: "put a button (or every button) back to its factory function",
                mods: &["persist"],
            },
        ],
        args: &[
            (
                "BUTTON",
                "an id from `neuron2 bind`: decimal, or hex with 0x",
            ),
            (
                "OUTPUT",
                "ctrl+s or key:ctrl+s, mouse:back, dpi:cycle (neuron2 catalogue)",
            ),
        ],
        examples: &[
            "neuron2 bind",
            "neuron2 bind slot 2",
            "neuron2 bind set 0x40 ctrl+s",
            "neuron2 bind set 0x40 mouse:back unverified",
            "neuron2 bind set 0x40 ctrl+s persist",
            "neuron2 bind clear all",
        ],
    },
    GroupSpec {
        name: "profile",
        about: "Profiles: named bundles of onboard settings",
        bare: "list the saved profiles (* marks the last applied)",
        bare_mods: NONE,
        target: Some(("NAME", "show one saved profile")),
        target_example: "work",
        verbs: &[
            VerbSpec {
                name: "apply",
                example: "work",
                reads: false,
                args: "NAME",
                about: "write a profile to the device",
                mods: &["volatile", "persist", "unverified"],
            },
            VerbSpec {
                name: "save",
                example: "work",
                reads: false,
                args: "NAME [look NAME]",
                about: "capture the device's settings as a profile",
                mods: &["persist"],
            },
            VerbSpec {
                name: "delete",
                example: "work",
                reads: false,
                args: "NAME",
                about: "delete a saved profile",
                mods: NONE,
            },
            VerbSpec {
                name: "diff",
                example: "work",
                reads: false,
                args: "A [B]",
                about: "compare two profiles, or one profile against the device",
                mods: NONE,
            },
            VerbSpec {
                name: "backup",
                example: "",
                reads: false,
                args: "",
                about: "write a timestamped snapshot of the device's settings",
                mods: NONE,
            },
        ],
        args: &[("NAME", "a profile name: letters, digits, - and _")],
        examples: &[
            "neuron2 profile",
            "neuron2 profile work",
            "neuron2 profile save work",
            "neuron2 profile apply work persist",
            "neuron2 profile diff work",
        ],
    },
    GroupSpec {
        name: "setup",
        about: "Check the data directory and connected hardware; prepare first use",
        bare: "create the data directories and test each device",
        bare_mods: NONE,
        target: None,
        target_example: "",
        verbs: &[VerbSpec {
            name: "adopt",
            example: "",
            reads: false,
            args: "",
            about: "also learn unknown connected devices",
            mods: NONE,
        }],
        args: &[],
        examples: &["neuron2 setup", "neuron2 setup adopt"],
    },
    GroupSpec {
        name: "catalogue",
        about: "List the names the command line understands (keys, colours, ...)",
        bare: "list every topic",
        bare_mods: NONE,
        target: Some(("TOPIC", "list one topic")),
        target_example: "keys",
        verbs: &[],
        args: &[("TOPIC", "keys, modifiers, mouse, dpi, colours")],
        examples: &["neuron2 catalogue", "neuron2 catalogue keys"],
    },
];

/// The group called `name`.
#[must_use]
pub fn group(name: &str) -> Option<&'static GroupSpec> {
    GROUPS.iter().find(|g| g.name == name)
}

/// The title of the table that ends every submenu; the height fitting never cuts it.
pub const NEXT_TITLE: &str = "next";

/// The "next" table: concrete command lines to run from here, one per row.
#[must_use]
pub fn next_table(rows: &[(String, String)]) -> Table {
    let mut t = Table::new(&["COMMAND", "WHAT IT DOES"]).title(NEXT_TITLE);
    for (cmd, what) in rows {
        t.push([cmd.as_str(), what.as_str()]);
    }
    t
}

fn line(g: &GroupSpec, words: &str, example: &str) -> String {
    let mut s = format!("neuron2 {}", g.name);
    for part in [words, example] {
        if !part.is_empty() {
            s.push(' ');
            s.push_str(part);
        }
    }
    s
}

fn help_row(g: &GroupSpec) -> (String, String) {
    (
        line(g, "help", ""),
        "verbs, arguments and modifier words".to_string(),
    )
}

/// What to run next from a group's view (`prefix` is `""` for the group, or the sub-menu word:
/// `stages`, `look`). Built from the verb metadata that drives `help`: state-changing verbs first,
/// then the ones that only show state, then `help`.
#[must_use]
pub fn group_next(g: &GroupSpec, prefix: &str) -> Table {
    let wanted = |v: &VerbSpec| {
        prefix.is_empty()
            || v.name
                .strip_prefix(prefix)
                .is_some_and(|rest| rest.starts_with(' '))
    };
    let mut rows = Vec::new();
    for reads in [false, true] {
        for v in g.verbs.iter().filter(|v| v.reads == reads && wanted(v)) {
            rows.push((line(g, v.name, v.example), v.about.to_string()));
        }
        if reads {
            if let Some((_, about)) = g.target.filter(|_| prefix.is_empty()) {
                rows.push((line(g, g.target_example, ""), about.to_string()));
            }
        }
    }
    rows.push(help_row(g));
    next_table(&rows)
}

/// What to run after a change: read it back (`view` is the group's view path), then `extra`
/// follow-ups, then `help`.
#[must_use]
pub fn follow_up(g: &GroupSpec, view: &str, extra: &[(&str, &str)]) -> Table {
    let mut rows = vec![(line(g, view, ""), "see the current state".to_string())];
    rows.extend(
        extra
            .iter()
            .map(|(c, w)| ((*c).to_string(), (*w).to_string())),
    );
    rows.push(help_row(g));
    next_table(&rows)
}

/// COMMAND / DESCRIPTION for every group.
#[must_use]
pub fn commands_table() -> Table {
    let mut t = Table::new(&["COMMAND", "DESCRIPTION"]).title("commands");
    for g in &GROUPS {
        t.push([g.name, g.about]);
    }
    t
}

/// The modifier words, all of them or only those in `only` (`safe` and `on` always stay).
#[must_use]
pub fn modifiers_table(only: Option<&[&str]>) -> Table {
    let all = only.is_none();
    let mut t = if all {
        Table::new(&["MODIFIER", "MEANING", "APPLIES TO"])
    } else {
        Table::new(&["MODIFIER", "MEANING"])
    }
    .title("modifier words (after the arguments)");
    for (word, meaning, applies) in MODIFIERS {
        let first = word.split(' ').next().unwrap_or(word);
        let keep =
            only.is_none_or(|o| o.contains(&first) || matches!(first, "safe" | "on" | "all"));
        if !keep {
            continue;
        }
        if all {
            t.push([word, meaning, applies]);
        } else {
            t.push([word, meaning]);
        }
    }
    t
}

/// `neuron2 help`: the command table, the modifier words and the shape of a command line.
#[must_use]
pub fn top_help() -> Out {
    let mut usage = Table::new(&["WRITE", "TO"]).title("grammar");
    usage.push(["neuron2", "overview: connected devices and commands"]);
    usage.push(["neuron2 <command>", "show the command's current state"]);
    usage.push(["neuron2 <command> <verb> <arguments>", "change something"]);
    usage.push([
        "neuron2 <command> help",
        "that command's verbs, arguments and modifiers",
    ]);
    usage.push([
        "... <modifier words>",
        "after the arguments: safe, on PID, volatile, ...",
    ]);
    Out::one(usage)
        .with(commands_table())
        .with(modifiers_table(None))
}

/// `neuron2 <group> help`.
#[must_use]
pub fn group_help(g: &GroupSpec) -> Out {
    let mut verbs =
        Table::new(&["VERB", "ARGUMENTS", "DESCRIPTION"]).title(format!("{} verbs", g.name));
    verbs.push(["(none)", "", g.bare]);
    if let Some((name, about)) = g.target {
        verbs.push([name, "", about]);
    }
    for v in g.verbs {
        verbs.push([v.name, v.args, v.about]);
    }
    let mut used: Vec<&str> = g.bare_mods.to_vec();
    for v in g.verbs {
        used.extend_from_slice(v.mods);
    }
    let mut out = Out::one(verbs);
    if !g.args.is_empty() {
        let mut t =
            Table::new(&["ARGUMENT", "VALID VALUES"]).title(format!("{} arguments", g.name));
        for (a, v) in g.args {
            t.push([*a, *v]);
        }
        out.push(t);
    }
    out.push(modifiers_table(Some(&used)));
    let mut ex = Table::new(&["EXAMPLE"]).title("examples");
    for e in g.examples {
        ex.push([*e]);
    }
    out.push(ex);
    out
}

/// The help for `group`, or the top-level help.
#[must_use]
pub fn help_for(group: Option<&GroupSpec>) -> Out {
    group.map_or_else(top_help, group_help)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn every_group_has_a_one_line_about_and_examples() {
        for g in &GROUPS {
            assert!(
                !g.about.is_empty() && !g.about.contains('\n') && g.about.chars().count() <= 80,
                "{}: {:?}",
                g.name,
                g.about
            );
            assert!(!g.examples.is_empty(), "{}", g.name);
            assert!(
                g.examples.iter().all(|e| e.starts_with("neuron2")),
                "{}",
                g.name
            );
        }
    }

    #[test]
    fn no_verb_is_called_show_or_list() {
        for g in &GROUPS {
            for v in g.verbs {
                let first = v.name.split(' ').next().unwrap();
                assert!(first != "show" && first != "list", "{}: {}", g.name, v.name);
            }
        }
    }

    #[test]
    fn nothing_in_the_vocabulary_has_a_dash_option() {
        let mut texts: Vec<String> = Vec::new();
        for g in &GROUPS {
            texts.push(g.about.to_string());
            texts.push(g.bare.to_string());
            texts.extend(g.examples.iter().map(ToString::to_string));
            for v in g.verbs {
                texts.push(format!("{} {} {}", v.name, v.args, v.about));
            }
        }
        for t in texts {
            assert!(!t.contains(" --"), "{t}");
        }
    }

    #[test]
    fn group_help_has_verbs_arguments_modifiers_and_examples() {
        let s = group_help(group("polling").unwrap()).ascii();
        for title in [
            "polling verbs",
            "polling arguments",
            "modifier words",
            "examples",
        ] {
            assert!(s.contains(title), "{title}: {s}");
        }
        assert!(
            crate::testing::has_row(&s, &["VERB", "ARGUMENTS", "DESCRIPTION"]),
            "{s}"
        );
        assert!(
            crate::testing::has_row(&s, &["set", "HZ", "set the polling rate"]),
            "{s}"
        );
        assert!(s.contains("2000, 4000, 8000"), "{s}");
        assert!(!s.contains("volatile"), "polling takes no volatile: {s}");
        let t = top_help().ascii();
        assert!(
            t.contains("MODIFIER") && t.contains("dry") && t.contains("catalogue"),
            "{t}"
        );
    }
}
