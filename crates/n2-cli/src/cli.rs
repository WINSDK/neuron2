//! The command-line grammar, parsed by hand: no flags and no dashes.
//!
//! `neuron2 [group] [verb or target] [arguments...] [modifier words...]`
//!
//! A group's bare form shows its state; verbs exist only for actions; `help` works everywhere.
//! Modifier words (`safe`, `on <pid>`, `volatile`, `persist`, `unverified`, `dry`) go after the
//! arguments and are checked against what the verb accepts ([`crate::help`] holds that table).
//! Parsing touches no device and no file.

use crate::help::{self, GroupSpec};
use crate::spec::{self, Topic};
use crate::tips::nearest;
use n2_device::writes::payload::{DPI_MAX, DPI_MIN, MAX_DPI_STAGES};
use n2_settings::Button;

/// A command line the grammar rejects: what is wrong and, usually, what to do instead.
#[derive(Debug, PartialEq, Eq)]
pub struct UsageError {
    pub message: String,
    pub tip: Option<String>,
}

type Res<T> = Result<T, UsageError>;

fn fail<T>(message: impl Into<String>, tip: impl Into<String>) -> Res<T> {
    Err(UsageError {
        message: message.into(),
        tip: Some(tip.into()),
    })
}

/// The modifiers that apply to every command.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Globals {
    /// `safe`: refuse every device write.
    pub safe: bool,
    /// `on <pid>`: the device to act on.
    pub pid: Option<u16>,
    /// `all`: print everything, however tall.
    pub all: bool,
}

/// What to do with the line.
#[derive(Debug)]
pub enum Action {
    /// Print help for a group, or the top-level help.
    Help(Option<&'static GroupSpec>),
    /// Run a command; `None` is the overview.
    Run(Option<Cmd>),
}

#[derive(Debug)]
pub struct Parsed {
    pub globals: Globals,
    pub action: Action,
}

#[derive(Debug)]
pub enum Cmd {
    Info,
    Discover,
    Adopt(AdoptArgs),
    Battery,
    Dpi(DpiArgs),
    Polling { hz: Option<u32> },
    Brightness { pct: Option<u8>, volatile: bool },
    Light { action: Option<LightCmd> },
    Bind { action: Option<BindCmd> },
    Profile { action: Option<ProfileCmd> },
    Setup(SetupArgs),
    Catalogue { topic: Option<Topic> },
}

#[derive(Debug)]
pub struct AdoptArgs {
    pub dry_run: bool,
}

#[derive(Debug, Default)]
pub struct DpiArgs {
    pub value: Option<u16>,
    pub y: Option<u16>,
    pub volatile: bool,
    pub action: Option<DpiCmd>,
}

#[derive(Debug)]
pub enum DpiCmd {
    Stages {
        values: Vec<u16>,
        active: u8,
        volatile: bool,
    },
}

#[derive(Debug)]
pub enum LightCmd {
    Show,
    Static {
        colour: String,
        volatile: bool,
    },
    Keys {
        assigns: Vec<String>,
        base: Option<String>,
        volatile: bool,
    },
    Look {
        action: Option<LookCmd>,
    },
}

#[derive(Debug)]
pub enum LookCmd {
    List,
    Show {
        name: String,
    },
    Save {
        name: String,
        colour: Option<String>,
        keys: Vec<String>,
    },
    Delete {
        name: String,
    },
    Apply {
        name: String,
        volatile: bool,
    },
}

#[derive(Debug)]
pub enum BindCmd {
    List {
        slot: u8,
    },
    Set {
        button: Button,
        output: String,
        persist: bool,
        allow_unverified: bool,
    },
    Clear {
        button: Option<Button>,
        all: bool,
        persist: bool,
    },
}

#[derive(Debug)]
pub enum ProfileCmd {
    List,
    Show {
        name: String,
    },
    Apply {
        name: String,
        volatile: bool,
        persist: bool,
        allow_unverified: bool,
    },
    Save {
        name: String,
        look: Option<String>,
        persist: bool,
    },
    Delete {
        name: String,
    },
    Diff {
        a: String,
        b: Option<String>,
    },
    Backup,
}

#[derive(Debug)]
pub struct SetupArgs {
    pub adopt: bool,
}

// ── modifiers ─────────────────────────────────────────────────────────────────────────────

#[derive(Debug, Default)]
struct Mods {
    safe: bool,
    pid: Option<u16>,
    volatile: bool,
    persist: bool,
    unverified: bool,
    dry: bool,
    all: bool,
}

impl Mods {
    /// The command-specific modifiers that were given (`safe` and `on` always apply).
    fn used(&self) -> Vec<&'static str> {
        let mut u = Vec::new();
        for (on, word) in [
            (self.volatile, "volatile"),
            (self.persist, "persist"),
            (self.unverified, "unverified"),
            (self.dry, "dry"),
        ] {
            if on {
                u.push(word);
            }
        }
        u
    }
}

const MOD_WORDS: [&str; 7] = [
    "safe",
    "on",
    "volatile",
    "persist",
    "unverified",
    "dry",
    "all",
];

fn is_mod_word(t: &str) -> bool {
    MOD_WORDS.contains(&t)
}

fn is_help_word(t: &str) -> bool {
    matches!(t, "help" | "-h" | "--help")
}

fn is_number(t: &str) -> bool {
    !t.is_empty() && t.bytes().all(|b| b.is_ascii_digit())
}

fn help_tip(g: &GroupSpec) -> String {
    format!("see `neuron2 {} help`", g.name)
}

/// Take the modifier words off the end of `args`, never cutting into the first `min` arguments
/// (so a profile may be called `dry`).
fn strip_mods(g: &GroupSpec, args: &[String], min: usize) -> Res<(Vec<String>, Mods)> {
    let mut v = args.to_vec();
    let mut m = Mods::default();
    loop {
        let n = v.len();
        if n > min {
            let hit = match v[n - 1].as_str() {
                "safe" => {
                    m.safe = true;
                    true
                }
                "volatile" => {
                    m.volatile = true;
                    true
                }
                "persist" => {
                    m.persist = true;
                    true
                }
                "unverified" => {
                    m.unverified = true;
                    true
                }
                "dry" => {
                    m.dry = true;
                    true
                }
                "all" => {
                    m.all = true;
                    true
                }
                _ => false,
            };
            if hit {
                v.pop();
                continue;
            }
        }
        if n >= min + 2 && v[n - 2] == "on" {
            m.pid = Some(spec::parse_pid(&v[n - 1]).or_else(|e| fail(e.to_string(), help_tip(g)))?);
            v.truncate(n - 2);
            continue;
        }
        break;
    }
    Ok((v, m))
}

/// The modifiers given must be ones this verb takes.
fn mods_ok(g: &GroupSpec, path: &str, m: &Mods) -> Res<()> {
    let allowed = g.mods_for(path);
    for used in m.used() {
        if !allowed.contains(&used) {
            let here = if allowed.is_empty() {
                "only `safe` and `on <pid>` apply here".to_string()
            } else {
                format!("here: {}, `safe`, `on <pid>`", allowed.join(", "))
            };
            return fail(
                format!(
                    "'{used}' does not apply to `neuron2 {}{}{path}`",
                    g.name,
                    if path.is_empty() { "" } else { " " }
                ),
                format!("{here}; {}", help_tip(g)),
            );
        }
    }
    Ok(())
}

// ── errors ────────────────────────────────────────────────────────────────────────────────

/// A word that is not a verb of `g`: the closest verb, or the pointer to the bare command.
fn unknown_verb<T>(g: &GroupSpec, tok: &str) -> Res<T> {
    let tip = if matches!(tok, "show" | "list" | "get" | "status" | "read" | "view") {
        format!(
            "there is no `{tok}` verb: the bare command shows it, `neuron2 {}`; {}",
            g.name,
            help_tip(g)
        )
    } else if let Some(n) = nearest(tok, g.verb_words()) {
        format!("did you mean '{n}'? {}", help_tip(g))
    } else {
        help_tip(g)
    };
    fail(
        format!("unknown word '{tok}' for `neuron2 {}`", g.name),
        tip,
    )
}

fn count_error<T>(g: &GroupSpec, path: &str, usage: &str, got: usize) -> Res<T> {
    fail(
        format!(
            "`neuron2 {} {path}` takes {usage}, got {got} word{}",
            g.name,
            if got == 1 { "" } else { "s" }
        ),
        help_tip(g),
    )
}

fn number<T: TryFrom<i64>>(g: &GroupSpec, what: &str, s: &str, lo: i64, hi: i64) -> Res<T> {
    let Ok(v) = s.parse::<i64>() else {
        return fail(
            format!("'{s}' is not valid for {what}: expected a whole number."),
            help_tip(g),
        );
    };
    match T::try_from(v) {
        Ok(t) if (lo..=hi).contains(&v) => Ok(t),
        _ => fail(
            format!("'{s}' is not valid for {what}: must be between {lo} and {hi}."),
            help_tip(g),
        ),
    }
}

fn dpi_value(g: &GroupSpec, s: &str) -> Res<u16> {
    number(g, "DPI", s, i64::from(DPI_MIN), i64::from(DPI_MAX))
}

fn dash_error(tok: &str) -> Option<UsageError> {
    if !tok.starts_with('-') || tok.len() < 2 {
        return None;
    }
    let word = match tok {
        "--safe" => "safe",
        "--pid" => "on <pid>",
        "--volatile" => "volatile",
        "--persist" => "persist",
        "--allow-unverified" => "unverified",
        "--dry-run" => "dry",
        "--active" => "active N",
        "--slot" => "slot N",
        "--colour" => "colour C",
        "--key" => "key K=C",
        "--base" => "base C",
        "--look" => "look NAME",
        "--all" => "all",
        "--adopt" => "adopt",
        "--y" => "a second number",
        _ => "",
    };
    Some(UsageError {
        message: format!("'{tok}': there are no dashes in neuron2 command lines"),
        tip: Some(if tok == "--json" {
            "tables are the only output; run `neuron2 help`".to_string()
        } else if word.is_empty() {
            "options are plain words after the arguments; run `neuron2 help`".to_string()
        } else {
            format!("write `{word}` as a word after the arguments; run `neuron2 help`")
        }),
    })
}

fn unknown_group(tok: &str) -> UsageError {
    let mut names: Vec<&str> = help::GROUPS.iter().map(|g| g.name).collect();
    names.push("help");
    let tip = match nearest(tok, names) {
        _ if tok == "list" => {
            "there is no `list`: bare `neuron2` shows the connected devices".to_string()
        }
        Some(n) => format!("did you mean '{n}'? run `neuron2 help` for the command list"),
        None => "run `neuron2 help` for the command list".to_string(),
    };
    UsageError {
        message: format!("unknown command '{tok}'"),
        tip: Some(tip),
    }
}

// ── entry ─────────────────────────────────────────────────────────────────────────────────

/// Parse the words after the program name.
pub fn parse(args: &[String]) -> Res<Parsed> {
    let run = |cmd: Option<Cmd>, m: &Mods| Parsed {
        globals: Globals {
            safe: m.safe,
            pid: m.pid,
            all: m.all,
        },
        action: Action::Run(cmd),
    };
    let helped = |g: Option<&'static GroupSpec>| Parsed {
        globals: Globals::default(),
        action: Action::Help(g),
    };
    let Some(first) = args.first() else {
        return Ok(run(None, &Mods::default()));
    };
    let group = help::group(first);
    // `help`, `-h` and `--help` all print the help tables (only `help` is documented).
    if is_help_word(first) {
        return Ok(helped(None));
    }
    if group.is_some() && args[1..].iter().any(|a| a == "-h" || a == "--help") {
        return Ok(helped(group));
    }
    if let Some(e) = args.iter().find_map(|a| dash_error(a)) {
        return Err(e);
    }
    let Some(g) = group else {
        // A line of nothing but modifiers (`neuron2 safe`) is the overview with that modifier.
        if is_mod_word(first) {
            let (rest, m) = strip_mods(&help::GROUPS[0], args, 0)?;
            if rest.is_empty() {
                return Ok(run(None, &m));
            }
        }
        return Err(unknown_group(first));
    };
    let rest = &args[1..];
    let sub_help = matches!(rest, [a, h] if matches!(a.as_str(), "stages" | "look") && h == "help");
    if (rest.len() == 1 && rest[0] == "help") || sub_help {
        return Ok(helped(Some(g)));
    }
    let (cmd, m) = parse_group(g, rest)?;
    Ok(run(Some(cmd), &m))
}

fn parse_group(g: &'static GroupSpec, rest: &[String]) -> Res<(Cmd, Mods)> {
    match g.name {
        "info" => bare(g, rest, Cmd::Info),
        "discover" => bare(g, rest, Cmd::Discover),
        "battery" => bare(g, rest, Cmd::Battery),
        "adopt" => {
            let (a, m) = strip_mods(g, rest, 0)?;
            if let Some(t) = a.first() {
                return unknown_verb(g, t);
            }
            mods_ok(g, "", &m)?;
            Ok((Cmd::Adopt(AdoptArgs { dry_run: m.dry }), m))
        }
        "dpi" => dpi(g, rest),
        "polling" => polling(g, rest),
        "brightness" => brightness(g, rest),
        "light" => light(g, rest),
        "bind" => bind(g, rest),
        "profile" => profile(g, rest),
        "setup" => setup(g, rest),
        _ => catalogue(g, rest),
    }
}

/// A group with no arguments at all.
fn bare(g: &GroupSpec, rest: &[String], cmd: Cmd) -> Res<(Cmd, Mods)> {
    let (a, m) = strip_mods(g, rest, 0)?;
    if let Some(t) = a.first() {
        return unknown_verb(g, t);
    }
    mods_ok(g, "", &m)?;
    Ok((cmd, m))
}

/// The first word of `rest` when it is a verb or target candidate (not a modifier word).
fn head(rest: &[String]) -> Option<&str> {
    rest.first().map(String::as_str).filter(|t| !is_mod_word(t))
}

/// `rest` has no words besides modifiers.
fn nothing_more(g: &GroupSpec, path: &str, rest: &[String]) -> Res<Mods> {
    let (a, m) = strip_mods(g, rest, 0)?;
    if let Some(t) = a.first() {
        return unknown_verb(g, t);
    }
    mods_ok(g, path, &m)?;
    Ok(m)
}

// ── dpi ───────────────────────────────────────────────────────────────────────────────────

fn dpi(g: &'static GroupSpec, rest: &[String]) -> Res<(Cmd, Mods)> {
    match head(rest) {
        Some("stages") => stages(g, &rest[1..]),
        Some("set") => set_dpi(g, &rest[1..]),
        Some(t) if is_number(t) => set_dpi(g, rest),
        Some(t) => unknown_verb(g, t),
        None => {
            let m = nothing_more(g, "", rest)?;
            Ok((Cmd::Dpi(DpiArgs::default()), m))
        }
    }
}

fn set_dpi(g: &GroupSpec, rest: &[String]) -> Res<(Cmd, Mods)> {
    let (a, m) = strip_mods(g, rest, 1)?;
    if a.is_empty() || a.len() > 2 {
        return count_error(g, "set", "X and optionally Y", a.len());
    }
    mods_ok(g, "set", &m)?;
    let x = dpi_value(g, &a[0])?;
    let y = a.get(1).map(|s| dpi_value(g, s)).transpose()?;
    Ok((
        Cmd::Dpi(DpiArgs {
            value: Some(x),
            y,
            volatile: m.volatile,
            action: None,
        }),
        m,
    ))
}

fn stages(g: &GroupSpec, rest: &[String]) -> Res<(Cmd, Mods)> {
    let (values_from, path) = match head(rest) {
        Some("set") => (&rest[1..], "stages set"),
        Some(t) if is_number(t) => (rest, "stages set"),
        Some(t) => return unknown_verb(g, t),
        None => {
            let m = nothing_more(g, "stages", rest)?;
            let cmd = DpiCmd::Stages {
                values: Vec::new(),
                active: 1,
                volatile: false,
            };
            return Ok((
                Cmd::Dpi(DpiArgs {
                    action: Some(cmd),
                    ..DpiArgs::default()
                }),
                m,
            ));
        }
    };
    let (a, m) = strip_mods(g, values_from, 1)?;
    mods_ok(g, path, &m)?;
    let (vals, act) = match a.iter().position(|t| t == "active") {
        Some(i) => (&a[..i], Some(&a[i + 1..])),
        None => (&a[..], None),
    };
    if vals.is_empty() || vals.len() > MAX_DPI_STAGES {
        return fail(
            format!(
                "dpi stages need 1 to {MAX_DPI_STAGES} values, got {}",
                vals.len()
            ),
            "give 1 to 5 stage values, like `neuron2 dpi stages set 400 800 1600`",
        );
    }
    let values = vals
        .iter()
        .map(|s| dpi_value(g, s))
        .collect::<Res<Vec<u16>>>()?;
    let active = match act {
        None => 1,
        Some([n]) => number::<u8>(g, "active", n, 0, 255)?,
        Some(_) => return fail("`active` takes one number", "like `... active 2`"),
    };
    Ok((
        Cmd::Dpi(DpiArgs {
            action: Some(DpiCmd::Stages {
                values,
                active,
                volatile: m.volatile,
            }),
            ..DpiArgs::default()
        }),
        m,
    ))
}

// ── polling, brightness ───────────────────────────────────────────────────────────────────

fn polling(g: &GroupSpec, rest: &[String]) -> Res<(Cmd, Mods)> {
    let from = match head(rest) {
        Some("set") => &rest[1..],
        Some(t) if is_number(t) => rest,
        Some(t) => return unknown_verb(g, t),
        None => {
            let m = nothing_more(g, "", rest)?;
            return Ok((Cmd::Polling { hz: None }, m));
        }
    };
    let (a, m) = strip_mods(g, from, 1)?;
    if a.len() != 1 {
        return count_error(g, "set", "HZ", a.len());
    }
    mods_ok(g, "set", &m)?;
    let hz = number::<u32>(g, "HZ", &a[0], 0, i64::from(u32::MAX))?;
    Ok((Cmd::Polling { hz: Some(hz) }, m))
}

fn brightness(g: &GroupSpec, rest: &[String]) -> Res<(Cmd, Mods)> {
    let from = match head(rest) {
        Some("set") => &rest[1..],
        Some(t) if is_number(t) => rest,
        Some(t) => return unknown_verb(g, t),
        None => {
            let m = nothing_more(g, "", rest)?;
            return Ok((
                Cmd::Brightness {
                    pct: None,
                    volatile: false,
                },
                m,
            ));
        }
    };
    let (a, m) = strip_mods(g, from, 1)?;
    if a.len() != 1 {
        return count_error(g, "set", "PCT", a.len());
    }
    mods_ok(g, "set", &m)?;
    let pct = number::<u8>(g, "PCT", &a[0], 0, 100)?;
    Ok((
        Cmd::Brightness {
            pct: Some(pct),
            volatile: m.volatile,
        },
        m,
    ))
}

// ── light ─────────────────────────────────────────────────────────────────────────────────

fn light(g: &GroupSpec, rest: &[String]) -> Res<(Cmd, Mods)> {
    let wrap = |a: LightCmd, m: Mods| Ok((Cmd::Light { action: Some(a) }, m));
    match head(rest) {
        None => {
            let m = nothing_more(g, "", rest)?;
            Ok((Cmd::Light { action: None }, m))
        }
        Some("static") => {
            let (a, m) = strip_mods(g, &rest[1..], 1)?;
            if a.len() != 1 {
                return count_error(g, "static", "COLOUR", a.len());
            }
            mods_ok(g, "static", &m)?;
            let volatile = m.volatile;
            wrap(
                LightCmd::Static {
                    colour: a[0].clone(),
                    volatile,
                },
                m,
            )
        }
        Some("keys") => {
            let (a, m) = strip_mods(g, &rest[1..], 1)?;
            mods_ok(g, "keys", &m)?;
            let (assigns, base) = match a.iter().position(|t| t == "base") {
                Some(i) if i + 2 == a.len() => (&a[..i], Some(a[i + 1].clone())),
                Some(_) => return fail("`base` takes one colour, last", "like `... base black`"),
                None => (&a[..], None),
            };
            if assigns.is_empty() {
                return count_error(g, "keys", "KEY=COLOUR pairs", 0);
            }
            if let Some(bad) = assigns.iter().find(|t| !t.contains('=')) {
                return fail(
                    format!("'{bad}' is not KEY=COLOUR, like 12=ff0000 or w=red"),
                    help_tip(g),
                );
            }
            let volatile = m.volatile;
            wrap(
                LightCmd::Keys {
                    assigns: assigns.to_vec(),
                    base,
                    volatile,
                },
                m,
            )
        }
        Some("look") => {
            let (cmd, m) = look(g, &rest[1..])?;
            wrap(LightCmd::Look { action: Some(cmd) }, m)
        }
        Some(t) => unknown_verb(g, t),
    }
}

fn look(g: &GroupSpec, rest: &[String]) -> Res<(LookCmd, Mods)> {
    let one_name = |path: &str, from: &[String]| -> Res<(String, Mods)> {
        let (a, m) = strip_mods(g, from, 1)?;
        if a.len() != 1 {
            return count_error(g, path, "NAME", a.len());
        }
        mods_ok(g, path, &m)?;
        Ok((a[0].clone(), m))
    };
    match head(rest) {
        None => {
            let m = nothing_more(g, "look", rest)?;
            Ok((LookCmd::List, m))
        }
        Some("save") => {
            let (a, m) = strip_mods(g, &rest[1..], 1)?;
            mods_ok(g, "look save", &m)?;
            let Some(name) = a.first() else {
                return count_error(g, "look save", "NAME", 0);
            };
            let mut colour = None;
            let mut keys = Vec::new();
            let mut it = a[1..].iter();
            while let Some(word) = it.next() {
                let Some(value) = it.next() else {
                    return fail(format!("'{word}' needs a value"), help_tip(g));
                };
                match word.as_str() {
                    "colour" | "color" => colour = Some(value.clone()),
                    "key" => keys.push(value.clone()),
                    other => {
                        return fail(
                            format!("unknown word '{other}' in `light look save`"),
                            "after the name: `colour C` and `key K=C`; see `neuron2 light help`",
                        );
                    }
                }
            }
            Ok((
                LookCmd::Save {
                    name: name.clone(),
                    colour,
                    keys,
                },
                m,
            ))
        }
        Some("delete") => {
            let (name, m) = one_name("look delete", &rest[1..])?;
            Ok((LookCmd::Delete { name }, m))
        }
        Some("apply") => {
            let (name, m) = one_name("look apply", &rest[1..])?;
            let volatile = m.volatile;
            Ok((LookCmd::Apply { name, volatile }, m))
        }
        Some(t) if matches!(t, "list" | "show") => unknown_verb(g, t),
        Some(_) => {
            let (name, m) = one_name("look", rest)?;
            Ok((LookCmd::Show { name }, m))
        }
    }
}

// ── bind ──────────────────────────────────────────────────────────────────────────────────

fn bind(g: &GroupSpec, rest: &[String]) -> Res<(Cmd, Mods)> {
    let wrap = |a: BindCmd, m: Mods| Ok((Cmd::Bind { action: Some(a) }, m));
    match head(rest) {
        None => {
            let m = nothing_more(g, "", rest)?;
            Ok((Cmd::Bind { action: None }, m))
        }
        Some("slot") => {
            let (a, m) = strip_mods(g, &rest[1..], 1)?;
            if a.len() != 1 {
                return count_error(g, "slot", "N", a.len());
            }
            mods_ok(g, "slot", &m)?;
            let slot = number::<u8>(g, "slot", &a[0], 0, 5)?;
            wrap(BindCmd::List { slot }, m)
        }
        Some("set") => {
            let (a, m) = strip_mods(g, &rest[1..], 2)?;
            if a.len() != 2 {
                return count_error(g, "set", "BUTTON and OUTPUT", a.len());
            }
            mods_ok(g, "set", &m)?;
            let button = spec::parse_button(&a[0]).or_else(|e| fail(e.to_string(), help_tip(g)))?;
            let (persist, allow_unverified) = (m.persist, m.unverified);
            wrap(
                BindCmd::Set {
                    button,
                    output: a[1].clone(),
                    persist,
                    allow_unverified,
                },
                m,
            )
        }
        Some("clear") => {
            let (a, m) = strip_mods(g, &rest[1..], 1)?;
            if a.len() != 1 {
                return count_error(g, "clear", "a BUTTON or `all`", a.len());
            }
            mods_ok(g, "clear", &m)?;
            let persist = m.persist;
            if a[0] == "all" {
                return wrap(
                    BindCmd::Clear {
                        button: None,
                        all: true,
                        persist,
                    },
                    m,
                );
            }
            let button = spec::parse_button(&a[0]).or_else(|e| fail(e.to_string(), help_tip(g)))?;
            wrap(
                BindCmd::Clear {
                    button: Some(button),
                    all: false,
                    persist,
                },
                m,
            )
        }
        Some(t) => unknown_verb(g, t),
    }
}

// ── profile ───────────────────────────────────────────────────────────────────────────────

fn profile(g: &GroupSpec, rest: &[String]) -> Res<(Cmd, Mods)> {
    let wrap = |a: ProfileCmd, m: Mods| Ok((Cmd::Profile { action: Some(a) }, m));
    let names = |path: &str, from: &[String], min: usize, max: usize| -> Res<(Vec<String>, Mods)> {
        let (a, m) = strip_mods(g, from, min)?;
        if a.len() < min || a.len() > max {
            return count_error(
                g,
                path,
                if max == 2 {
                    "A and optionally B"
                } else {
                    "NAME"
                },
                a.len(),
            );
        }
        mods_ok(g, path, &m)?;
        Ok((a, m))
    };
    match head(rest) {
        None => {
            let m = nothing_more(g, "", rest)?;
            Ok((Cmd::Profile { action: None }, m))
        }
        Some("apply") => {
            let (a, m) = names("apply", &rest[1..], 1, 1)?;
            if m.volatile && m.persist {
                return fail(
                    "`volatile` and `persist` exclude each other",
                    "pick one, or neither to follow the profile",
                );
            }
            let (volatile, persist, allow_unverified) = (m.volatile, m.persist, m.unverified);
            wrap(
                ProfileCmd::Apply {
                    name: a[0].clone(),
                    volatile,
                    persist,
                    allow_unverified,
                },
                m,
            )
        }
        Some("save") => {
            let (a, m) = strip_mods(g, &rest[1..], 1)?;
            mods_ok(g, "save", &m)?;
            let look = match a.as_slice() {
                [_] => None,
                [_, w, l] if w == "look" => Some(l.clone()),
                other => {
                    return count_error(g, "save", "NAME and optionally `look NAME`", other.len());
                }
            };
            let persist = m.persist;
            wrap(
                ProfileCmd::Save {
                    name: a[0].clone(),
                    look,
                    persist,
                },
                m,
            )
        }
        Some("delete") => {
            let (a, m) = names("delete", &rest[1..], 1, 1)?;
            wrap(ProfileCmd::Delete { name: a[0].clone() }, m)
        }
        Some("diff") => {
            let (a, m) = names("diff", &rest[1..], 1, 2)?;
            wrap(
                ProfileCmd::Diff {
                    a: a[0].clone(),
                    b: a.get(1).cloned(),
                },
                m,
            )
        }
        Some("backup") => {
            let m = nothing_more(g, "backup", &rest[1..])?;
            wrap(ProfileCmd::Backup, m)
        }
        Some(t) if matches!(t, "list" | "show") => unknown_verb(g, t),
        Some(_) => {
            let (a, m) = names("", rest, 1, 1)?;
            wrap(ProfileCmd::Show { name: a[0].clone() }, m)
        }
    }
}

// ── setup, catalogue ──────────────────────────────────────────────────────────────────────

fn setup(g: &GroupSpec, rest: &[String]) -> Res<(Cmd, Mods)> {
    match head(rest) {
        None => {
            let m = nothing_more(g, "", rest)?;
            Ok((Cmd::Setup(SetupArgs { adopt: false }), m))
        }
        Some("adopt") => {
            let m = nothing_more(g, "adopt", &rest[1..])?;
            Ok((Cmd::Setup(SetupArgs { adopt: true }), m))
        }
        Some(t) => unknown_verb(g, t),
    }
}

fn catalogue(g: &GroupSpec, rest: &[String]) -> Res<(Cmd, Mods)> {
    let Some(t) = head(rest) else {
        let m = nothing_more(g, "", rest)?;
        return Ok((Cmd::Catalogue { topic: None }, m));
    };
    let Some(topic) = Topic::parse(t) else {
        let tip = match nearest(t, Topic::names()) {
            Some(n) => format!("did you mean '{n}'? topics: {}", Topic::names().join(", ")),
            None => format!("topics: {}", Topic::names().join(", ")),
        };
        return fail(format!("'{t}' is not a catalogue topic"), tip);
    };
    let m = nothing_more(g, "", &rest[1..])?;
    Ok((Cmd::Catalogue { topic: Some(topic) }, m))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    fn p(line: &str) -> Res<Parsed> {
        let words: Vec<String> = line.split_whitespace().map(String::from).collect();
        parse(&words)
    }

    fn cmd(line: &str) -> Cmd {
        match p(line).unwrap_or_else(|e| panic!("{line}: {e:?}")).action {
            Action::Run(Some(c)) => c,
            other => panic!("{line}: {other:?}"),
        }
    }

    fn err(line: &str) -> UsageError {
        match p(line) {
            Err(e) => e,
            Ok(x) => panic!("{line} should fail: {x:?}"),
        }
    }

    fn tip(line: &str) -> String {
        err(line).tip.unwrap_or_default()
    }

    #[test]
    fn bare_and_help_forms() {
        assert!(matches!(p("").unwrap().action, Action::Run(None)));
        assert!(matches!(p("help").unwrap().action, Action::Help(None)));
        assert!(matches!(p("--help").unwrap().action, Action::Help(None)));
        assert!(matches!(p("-h").unwrap().action, Action::Help(None)));
        for line in ["polling help", "polling --help", "polling -h"] {
            let Action::Help(Some(g)) = p(line).unwrap().action else {
                panic!("{line}")
            };
            assert_eq!(g.name, "polling");
        }
        for line in ["dpi stages help", "light look help"] {
            assert!(
                matches!(p(line).unwrap().action, Action::Help(Some(_))),
                "{line}"
            );
        }
        for g in &help::GROUPS {
            let Action::Help(Some(h)) = p(&format!("{} help", g.name)).unwrap().action else {
                panic!("{}", g.name)
            };
            assert_eq!(h.name, g.name);
        }
    }

    #[test]
    fn global_modifiers_in_any_order_after_the_arguments() {
        let x = p("dpi set 1600 safe on 00a8").unwrap();
        assert_eq!(
            x.globals,
            Globals {
                safe: true,
                pid: Some(0xa8),
                all: false
            }
        );
        let x = p("info on 0xA8").unwrap();
        assert_eq!(x.globals.pid, Some(0xa8));
        let x = p("battery safe").unwrap();
        assert!(x.globals.safe);
        assert!(matches!(p("safe").unwrap().action, Action::Run(None)));
        assert!(p("safe").unwrap().globals.safe);
        assert!(tip("info on zz").contains("help"));
    }

    #[test]
    fn all_is_a_global_modifier_but_still_an_argument_where_it_is_one() {
        assert!(p("battery all").unwrap().globals.all);
        assert!(p("dpi set 1600 all").unwrap().globals.all);
        assert!(p("all").unwrap().globals.all);
        // `bind clear all` keeps `all` as the argument; a second one is the modifier
        let x = p("bind clear all").unwrap();
        assert!(!x.globals.all);
        assert!(matches!(
            x.action,
            Action::Run(Some(Cmd::Bind {
                action: Some(BindCmd::Clear { all: true, .. })
            }))
        ));
        assert!(p("bind clear 5 all").unwrap().globals.all);
        assert!(p("bind clear all all").unwrap().globals.all);
    }

    #[test]
    fn no_dashes_anywhere() {
        for (line, word) in [
            ("dpi set 1600 --volatile", "volatile"),
            ("--safe dpi", "safe"),
            ("info --pid 00a8", "on <pid>"),
            ("bind set 5 a --allow-unverified", "unverified"),
            ("adopt --dry-run", "dry"),
            ("bind list --slot 2", "slot N"),
        ] {
            let e = err(line);
            assert!(e.message.contains("no dashes"), "{line}: {e:?}");
            assert!(e.tip.unwrap().contains(word), "{line}");
        }
        assert!(tip("--json list").contains("tables"));
    }

    #[test]
    fn polling_brightness_and_dpi_forms() {
        assert!(matches!(cmd("polling"), Cmd::Polling { hz: None }));
        assert!(matches!(
            cmd("polling set 500"),
            Cmd::Polling { hz: Some(500) }
        ));
        assert!(matches!(cmd("polling 500"), Cmd::Polling { hz: Some(500) }));
        assert!(matches!(
            cmd("brightness set 40 volatile"),
            Cmd::Brightness {
                pct: Some(40),
                volatile: true
            }
        ));
        assert!(matches!(
            cmd("brightness 40"),
            Cmd::Brightness {
                pct: Some(40),
                volatile: false
            }
        ));
        assert!(matches!(
            cmd("brightness"),
            Cmd::Brightness { pct: None, .. }
        ));
        let Cmd::Dpi(a) = cmd("dpi") else { panic!() };
        assert!(a.value.is_none() && a.action.is_none());
        let Cmd::Dpi(a) = cmd("dpi set 1600 800 volatile") else {
            panic!()
        };
        assert_eq!((a.value, a.y, a.volatile), (Some(1600), Some(800), true));
        let Cmd::Dpi(a) = cmd("dpi 1600") else {
            panic!()
        };
        assert_eq!((a.value, a.y, a.volatile), (Some(1600), None, false));
    }

    #[test]
    fn dpi_stages_forms() {
        let stages = |line: &str| {
            let Cmd::Dpi(a) = cmd(line) else { panic!() };
            let Some(DpiCmd::Stages {
                values,
                active,
                volatile,
            }) = a.action
            else {
                panic!()
            };
            (values, active, volatile)
        };
        assert_eq!(stages("dpi stages"), (vec![], 1, false));
        assert_eq!(
            stages("dpi stages set 400 800 1600 active 2"),
            (vec![400, 800, 1600], 2, false)
        );
        assert_eq!(
            stages("dpi stages 400 800 volatile"),
            (vec![400, 800], 1, true)
        );
        assert!(err("dpi stages set").message.contains("1 to 5"));
        assert!(
            err("dpi stages set 100 200 300 400 500 600")
                .message
                .contains("1 to 5")
        );
        assert!(err("dpi stages set 400 active").message.contains("active"));
        assert!(
            err("dpi stages set 400 active 1 2")
                .message
                .contains("active")
        );
    }

    #[test]
    fn value_ranges_are_checked_with_plain_words() {
        assert_eq!(
            err("dpi set 50").message,
            "'50' is not valid for DPI: must be between 100 and 45000."
        );
        assert!(err("dpi set 45001").message.contains("must be between"));
        assert!(
            p("dpi set 40000").is_ok(),
            "the writer's range, not a narrower one"
        );
        assert!(
            err("dpi set abc")
                .message
                .contains("expected a whole number")
        );
        assert!(err("brightness set 101").message.contains("0 and 100"));
        assert!(err("polling set 1.5").message.contains("whole number"));
        assert!(err("bind slot 6").message.contains("0 and 5"));
        assert!(err("dpi set").message.contains("takes X"));
        assert!(err("dpi set 1 2 3").message.contains("got 3 words"));
    }

    #[test]
    fn light_forms() {
        assert!(matches!(cmd("light"), Cmd::Light { action: None }));
        let Cmd::Light {
            action: Some(LightCmd::Static { colour, volatile }),
        } = cmd("light static ff8800 volatile")
        else {
            panic!()
        };
        assert_eq!((colour.as_str(), volatile), ("ff8800", true));
        let Cmd::Light {
            action: Some(LightCmd::Keys { assigns, base, .. }),
        } = cmd("light keys 1=red 2=00f base black")
        else {
            panic!()
        };
        assert_eq!((assigns.len(), base.as_deref()), (2, Some("black")));
        assert!(err("light keys").message.contains("takes KEY=COLOUR"));
        assert!(err("light keys red").message.contains("is not KEY=COLOUR"));
        assert!(err("light keys 1=red base").message.contains("base"));
        let look = |line: &str| {
            let Cmd::Light {
                action: Some(LightCmd::Look { action: Some(a) }),
            } = cmd(line)
            else {
                panic!("{line}")
            };
            a
        };
        assert!(matches!(look("light look"), LookCmd::List));
        assert!(matches!(look("light look warm"), LookCmd::Show { name } if name == "warm"));
        assert!(matches!(
            look("light look delete warm"),
            LookCmd::Delete { .. }
        ));
        assert!(matches!(
            look("light look apply warm volatile"),
            LookCmd::Apply { volatile: true, .. }
        ));
        let LookCmd::Save { name, colour, keys } =
            look("light look save warm colour ff8000 key 3=fff key 4=red")
        else {
            panic!()
        };
        assert_eq!(
            (name.as_str(), colour.as_deref(), keys),
            (
                "warm",
                Some("ff8000"),
                vec!["3=fff".to_string(), "4=red".to_string()]
            )
        );
        assert!(
            err("light look save warm colour")
                .message
                .contains("needs a value")
        );
        assert!(
            err("light look save warm shade red")
                .message
                .contains("unknown word")
        );
        assert!(err("light look save").message.contains("takes NAME"));
    }

    #[test]
    fn bind_forms() {
        assert!(matches!(cmd("bind"), Cmd::Bind { action: None }));
        assert!(matches!(
            cmd("bind slot 2"),
            Cmd::Bind {
                action: Some(BindCmd::List { slot: 2 })
            }
        ));
        let Cmd::Bind {
            action:
                Some(BindCmd::Set {
                    button,
                    output,
                    persist,
                    allow_unverified,
                }),
        } = cmd("bind set 0x4b key:ctrl+s persist unverified")
        else {
            panic!()
        };
        assert_eq!(
            (button, output.as_str(), persist, allow_unverified),
            (Button(0x4b), "key:ctrl+s", true, true)
        );
        assert!(matches!(
            cmd("bind clear all persist"),
            Cmd::Bind {
                action: Some(BindCmd::Clear {
                    all: true,
                    persist: true,
                    ..
                })
            }
        ));
        let Cmd::Bind {
            action: Some(BindCmd::Clear { button, all, .. }),
        } = cmd("bind clear 5")
        else {
            panic!()
        };
        assert_eq!((button, all), (Some(Button(5)), false));
        assert!(err("bind set 999 a").message.contains("button"));
        assert!(err("bind set 5").message.contains("BUTTON and OUTPUT"));
        assert!(err("bind clear").message.contains("BUTTON"));
    }

    #[test]
    fn profile_forms() {
        assert!(matches!(cmd("profile"), Cmd::Profile { action: None }));
        assert!(matches!(
            cmd("profile work"),
            Cmd::Profile { action: Some(ProfileCmd::Show { name }) } if name == "work"
        ));
        let Cmd::Profile {
            action:
                Some(ProfileCmd::Apply {
                    name,
                    volatile,
                    persist,
                    allow_unverified,
                }),
        } = cmd("profile apply work persist unverified")
        else {
            panic!()
        };
        assert_eq!(
            (name.as_str(), volatile, persist, allow_unverified),
            ("work", false, true, true)
        );
        assert!(
            err("profile apply work persist volatile")
                .message
                .contains("exclude")
        );
        assert!(matches!(
            cmd("profile save work look warm persist"),
            Cmd::Profile {
                action: Some(ProfileCmd::Save { persist: true, look: Some(l), .. })
            } if l == "warm"
        ));
        assert!(matches!(
            cmd("profile delete work"),
            Cmd::Profile {
                action: Some(ProfileCmd::Delete { .. })
            }
        ));
        let Cmd::Profile {
            action: Some(ProfileCmd::Diff { a, b }),
        } = cmd("profile diff a b")
        else {
            panic!()
        };
        assert_eq!((a.as_str(), b.as_deref()), ("a", Some("b")));
        assert!(matches!(
            cmd("profile backup"),
            Cmd::Profile {
                action: Some(ProfileCmd::Backup)
            }
        ));
        // a profile may be named like a modifier word: it is only a modifier after the arguments
        assert!(matches!(
            cmd("profile apply dry"),
            Cmd::Profile { action: Some(ProfileCmd::Apply { name, .. }) } if name == "dry"
        ));
        assert!(err("profile apply").message.contains("takes NAME"));
        assert!(err("profile diff").message.contains("got 0 words"));
    }

    #[test]
    fn setup_adopt_and_catalogue() {
        assert!(matches!(
            cmd("setup"),
            Cmd::Setup(SetupArgs { adopt: false })
        ));
        assert!(matches!(
            cmd("setup adopt"),
            Cmd::Setup(SetupArgs { adopt: true })
        ));
        assert!(matches!(
            cmd("adopt dry"),
            Cmd::Adopt(AdoptArgs { dry_run: true })
        ));
        assert!(matches!(
            cmd("adopt"),
            Cmd::Adopt(AdoptArgs { dry_run: false })
        ));
        assert!(matches!(cmd("catalogue"), Cmd::Catalogue { topic: None }));
        assert!(matches!(
            cmd("catalogue keys"),
            Cmd::Catalogue {
                topic: Some(Topic::Keys)
            }
        ));
        assert!(tip("catalogue colour").contains("did you mean 'colours'"));
    }

    #[test]
    fn modifiers_must_apply_to_the_verb() {
        let e = err("polling set 500 volatile");
        assert!(
            e.message
                .contains("'volatile' does not apply to `neuron2 polling set`"),
            "{e:?}"
        );
        assert!(e.tip.unwrap().contains("neuron2 polling help"));
        assert!(err("battery persist").message.contains("does not apply"));
        assert!(
            err("bind set 5 a volatile")
                .message
                .contains("does not apply")
        );
        assert!(err("dpi dry").message.contains("does not apply"));
        assert!(p("bind set 5 a persist unverified safe").is_ok());
    }

    #[test]
    fn there_is_no_show_or_list_verb() {
        for line in [
            "polling show",
            "light show",
            "info show",
            "dpi show",
            "bind list",
            "profile show work",
            "profile list",
            "light look list",
            "dpi stages show",
            "light look list",
            "light look show warm",
        ] {
            let e = err(line);
            assert!(
                e.message.contains("unknown word") || e.message.contains("takes"),
                "{line}: {e:?}"
            );
        }
        let t = tip("polling show");
        assert!(
            t.contains("no `show` verb") && t.contains("`neuron2 polling`"),
            "{t}"
        );
        assert!(tip("bind list").contains("no `list` verb"));
        assert!(tip("light show").contains("neuron2 light"));
    }

    #[test]
    fn typos_suggest_the_closest_verb_or_command() {
        assert!(tip("polling sett 500").contains("did you mean 'set'?"));
        assert!(tip("profile aply work").contains("help"));
        assert!(tip("bind clar 5").contains("did you mean 'clear'?"));
        assert!(tip("batery").contains("did you mean 'battery'?"));
        assert!(tip("zzzzzz").contains("neuron2 help"));
        assert!(err("batery").message.contains("unknown command 'batery'"));
        assert!(tip("dpi sett 5").contains("did you mean 'set'?"));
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
            assert!(p(gone).is_err(), "{gone} must not exist");
        }
    }

    #[test]
    fn list_is_not_a_command_the_overview_shows_devices() {
        let e = err("list");
        assert_eq!(e.message, "unknown command 'list'");
        assert!(
            e.tip
                .unwrap()
                .contains("bare `neuron2` shows the connected devices")
        );
    }

    #[test]
    fn extra_words_after_a_bare_command_are_unknown() {
        assert!(
            err("battery extra")
                .message
                .contains("unknown word 'extra'")
        );
        assert!(err("info 5").message.contains("unknown word"));
    }
}
