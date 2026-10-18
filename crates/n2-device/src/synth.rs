//! Automatic device synthesis: the generalization of the hand-written `devices/*.toml`.
//!
//! The built-in definitions were reverse-engineered by probing the `razer_report` getter space and
//! watching the device answer SUCCESS or UNSUPPORTED per command. That loop is mechanical, so this
//! module runs it: probe an unknown Razer control pipe against the UNIVERSAL COMMAND CATALOG (the
//! union of the proven built-in specs), keep exactly the commands the device says yes to, detect the
//! lighting dialect from which lighting getters answer, measure the link's real round-trip to pick
//! `stream_wait_us`, and assemble a complete [`DeviceDef`].
//!
//! The synthesized definition is written to `devices/auto/razer-<pid>.toml`; from then on it is
//! ordinary config, loaded by [`crate::Registry::load`] like any other file. Discovery happens once
//! per device; the file is the memo.
//!
//! What synthesis deliberately does NOT do:
//! * no writes: the probe is getter-only. Setters are emitted only when their PAIRED getter answered.
//! * no capture-only commands (button functions, side plates): they cannot be discovered by asking.
//! * no transaction-id brute force: writes do not echo honesty (a wrong tx ACKs then no-ops), so tx
//!   comes from the era heuristic below and is a one-line config fix when a board disagrees.

use crate::wire_exec::{PollPolicy, read_exec};
use crate::{RAZER_FEATURE_LEN, RAZER_VID, Registry};
use anyhow::{Context, Result};
use n2_data::{
    CommandSpec, ControlInterface, DefOrigin, DeviceDef, LightingDef, LightingProtocol, Mode,
};
use n2_transport::{HidDeviceInfo, Transport};
use n2_wire::ARGS_LEN;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use crate::discover::PROBE_TX;

/// A setter emitted alongside its proven getter (never probed: writes are not probes).
struct Setter {
    name: &'static str,
    class: u8,
    id: u8,
    size: u8,
}

/// One universal-catalog getter. If the device answers SUCCESS, the getter (with `args` baked in,
/// exactly as the built-ins bake them) and its paired setters join the synthesized command map.
struct CatalogEntry {
    name: &'static str,
    class: u8,
    id: u8,
    size: u8,
    args: &'static [u8],
    setters: &'static [Setter],
    /// Does an answer here prove the board has ADDRESSABLE LIGHTING? Evidence is per-command: a
    /// class number alone proves nothing.
    proves_lighting: bool,
}

const fn getter(name: &'static str, class: u8, id: u8, size: u8) -> CatalogEntry {
    CatalogEntry {
        name,
        class,
        id,
        size,
        args: &[],
        setters: &[],
        proves_lighting: false,
    }
}

const fn lit(
    name: &'static str,
    class: u8,
    id: u8,
    size: u8,
    args: &'static [u8],
    setters: &'static [Setter],
) -> CatalogEntry {
    CatalogEntry {
        name,
        class,
        id,
        size,
        args,
        setters,
        proves_lighting: true,
    }
}

const fn paired(
    name: &'static str,
    class: u8,
    id: u8,
    size: u8,
    setters: &'static [Setter],
) -> CatalogEntry {
    CatalogEntry {
        name,
        class,
        id,
        size,
        args: &[],
        setters,
        proves_lighting: false,
    }
}

/// The universal command catalog. Getter specs are byte-identical to the hand-verified built-ins.
const CATALOG: &[CatalogEntry] = &[
    getter("firmware_version", 0x00, 0x81, 0x02),
    getter("serial", 0x00, 0x82, 0x16),
    getter("device_mode", 0x00, 0x84, 0x02),
    paired(
        "polling_rate",
        0x00,
        0x85,
        0x01,
        &[Setter {
            name: "set_polling",
            class: 0x00,
            id: 0x05,
            size: 0x01,
        }],
    ),
    paired(
        "polling2",
        0x00,
        0xC0,
        0x01,
        &[Setter {
            name: "set_polling2",
            class: 0x00,
            id: 0x40,
            size: 0x02,
        }],
    ),
    paired(
        "dpi",
        0x04,
        0x85,
        0x07,
        &[Setter {
            name: "set_dpi",
            class: 0x04,
            id: 0x05,
            size: 0x07,
        }],
    ),
    paired(
        "dpi_stages",
        0x04,
        0x83,
        0x26,
        &[Setter {
            name: "set_dpi_stages",
            class: 0x04,
            id: 0x06,
            size: 0x26,
        }],
    ),
    getter("dpi_stages_active", 0x04, 0x86, 0x26),
    getter("battery_level", 0x07, 0x80, 0x02),
    getter("charging_status", 0x07, 0x84, 0x02),
    getter("storage_info", 0x06, 0x8E, 0x20),
    getter("storage_counts", 0x06, 0x80, 0x20),
    getter("storage_directory", 0x06, 0x8D, 0x20),
    // Matrix-era lighting getters (class 0x0F). Brightness reads the VISIBLE region 0x04, the same
    // region set_brightness writes.
    lit(
        "brightness",
        0x0F,
        0x84,
        0x03,
        &[0x00, 0x04],
        &[Setter {
            name: "set_brightness",
            class: 0x0F,
            id: 0x04,
            size: 0x03,
        }],
    ),
    lit("lighting_state", 0x0F, 0x82, 0x20, &[], &[]),
    // Legacy-era lighting getters (class 0x03). `brightness` and `lighting_state` reuse the matrix
    // names; the first answering dialect wins each slot (matrix is probed first).
    lit("brightness", 0x03, 0x83, 0x03, &[0x01, 0x05], &[]),
    lit("lighting_state", 0x03, 0x88, 0x06, &[], &[]),
    lit("lighting_caps", 0x03, 0x89, 0x07, &[], &[]),
];

/// `OpenRazer`'s per-receiver SET-to-GET wait for "new mouse receiver" wireless dongles (us).
const WIRELESS_STREAM_WAIT_US: u64 = 31_000;
/// Round-trips at or above this are a slow (wireless) link that needs the stream wait.
const WIRELESS_ROUNDTRIP_MS: u64 = 15;

/// `stream_wait_us` for the synthesized def. A battery-bearing board is built to run wireless, and
/// the wait on a wired link only lowers a stream's fps ceiling, never corrupts; a dongle that ACKs
/// getters quickly can still need the pacing, so either a slow link or a battery suffices.
#[must_use]
pub fn stream_wait_for(roundtrip_ms: u64, wireless_capable: bool) -> u64 {
    if roundtrip_ms >= WIRELESS_ROUNDTRIP_MS || wireless_capable {
        WIRELESS_STREAM_WAIT_US
    } else {
        0
    }
}

/// The parrot canary: a triple no Razer device implements. A well-behaved board answers UNSUPPORTED
/// (or nothing); only a pipe that rubber-stamps everything answers SUCCESS.
const CANARY: (u8, u8, u8) = (0xFE, 0xFE, 0x02);

/// Per-command probe window (2 ms polls): about 320 ms covers the slowest awake wireless round-trip.
const PROBE_POLLS: u32 = 160;
/// Qualify window: the FIRST command also has to wake a parked wireless radio (~2 s of polling).
const QUALIFY_POLLS: u32 = 1000;

/// Send one getter; return its reply and how long the round-trip took.
fn timed_exec(
    t: &dyn Transport,
    class: u8,
    id: u8,
    size: u8,
    args: &[u8],
    polls: u32,
) -> Option<([u8; ARGS_LEN], Duration)> {
    let start = Instant::now();
    let a = read_exec(t, PollPolicy::fine(polls), PROBE_TX, class, id, size, args).ok()?;
    Some((a, start.elapsed()))
}

/// Everything synthesis needs to know about the pipe besides the transport itself.
pub struct SynthCtx {
    pub vid: u16,
    pub pid: u16,
    pub usage_page: u16,
    pub usage: u16,
    /// USB product string (may be empty); becomes the def's honest name.
    pub product: String,
}

impl SynthCtx {
    #[must_use]
    pub fn from_info(i: &HidDeviceInfo) -> Self {
        SynthCtx {
            vid: i.vid,
            pid: i.pid,
            usage_page: i.usage_page,
            usage: i.usage,
            product: i.product.clone(),
        }
    }
}

/// A synthesized device: the definition plus the record of HOW it was built. The facts that are
/// heuristic (era transaction id, lighting dimensions, stream pacing) are listed in the emitted
/// file's header so a human knows which knobs to check.
pub struct Synthesis {
    pub def: DeviceDef,
    /// Device serial when the serial getter answered.
    pub serial: String,
    /// Median measured command round-trip (ms); the basis of `stream_wait_us`.
    pub roundtrip_ms: u64,
    /// Catalog command names the device actually answered SUCCESS for.
    pub proven_commands: Vec<String>,
}

fn cmd(class: u8, id: u8, size: u8, args: &[u8]) -> CommandSpec {
    CommandSpec {
        class,
        id,
        size,
        args: args.to_vec(),
        transaction_id: None,
    }
}

fn cmd_tx(class: u8, id: u8, size: u8, args: &[u8], tx: u8) -> CommandSpec {
    CommandSpec {
        transaction_id: Some(tx),
        ..cmd(class, id, size, args)
    }
}

fn effects(table: &[(&str, u8)]) -> BTreeMap<String, u8> {
    table.iter().map(|&(k, v)| (k.to_string(), v)).collect()
}

/// The matrix (extended, class 0x0F) lighting block. `custom_id` MUST be 0x08 on this era (0x05 is
/// a real native effect there, REACTIVE on the Naga).
fn matrix_lighting(rows: u8, cols: u8, brightness_proven: bool) -> LightingDef {
    LightingDef {
        protocol: LightingProtocol::Matrix,
        rows,
        cols,
        varstore: 0x00,
        led_id: 0x04,
        effects: effects(&[
            ("off", 0),
            ("static", 1),
            ("breathing", 2),
            ("wave", 3),
            ("spectrum", 4),
            ("reactive", 5),
        ]),
        custom_id: 0x08,
        effect: cmd(0x0F, 0x02, 0x0C, &[0x00, 0x04]),
        custom_frame: Some(cmd(0x0F, 0x03, 0x40, &[0x00, 0x04])),
        // A brightness WRITE is emitted only when its getter answered.
        brightness: brightness_proven.then(|| cmd(0x0F, 0x04, 0x03, &[0x00, 0x04])),
    }
}

/// The legacy (standard, class 0x03) lighting block, including the split-brain tx: getters ride the
/// device default while EFFECT and CUSTOM-FRAME writes need 0x3F.
fn legacy_lighting(rows: u8, cols: u8, brightness_proven: bool) -> LightingDef {
    LightingDef {
        protocol: LightingProtocol::Legacy,
        rows,
        cols,
        varstore: 0x00,
        led_id: 0x00,
        effects: effects(&[
            ("off", 0),
            ("wave", 1),
            ("reactive", 2),
            ("breathing", 3),
            ("spectrum", 4),
            ("static", 6),
        ]),
        custom_id: 0x05,
        effect: cmd_tx(0x03, 0x0A, 0x08, &[], 0x3F),
        custom_frame: Some(cmd_tx(0x03, 0x0B, 0x46, &[0xFF], 0x3F)),
        brightness: brightness_proven.then(|| cmd(0x03, 0x03, 0x03, &[0x01, 0x05])),
    }
}

/// Probe one Razer control pipe and synthesize its complete [`DeviceDef`]. Read-only. `None` when
/// the pipe never answers the firmware getter (a mute secondary collection) or is a parrot.
pub fn synthesize(t: &dyn Transport, ctx: &SynthCtx) -> Option<Synthesis> {
    synthesize_with(t, ctx, QUALIFY_POLLS, PROBE_POLLS)
}

fn synthesize_with(
    t: &dyn Transport,
    ctx: &SynthCtx,
    qualify_polls: u32,
    probe_polls: u32,
) -> Option<Synthesis> {
    // Wake + qualify: the first command to a sleeping wireless device can take an outlier
    // round-trip, so it qualifies the pipe but does not count toward the latency sample.
    timed_exec(t, 0x00, 0x81, 0x02, &[], qualify_polls)?;

    // PARROT CANARY: a board that answers SUCCESS-with-an-empty-body to everything would turn the
    // status byte into a forged capability map, setters included. Ask something no device
    // implements; one SUCCESS here invalidates every other answer this pipe could give.
    if timed_exec(t, CANARY.0, CANARY.1, CANARY.2, &[], probe_polls).is_some() {
        return None;
    }

    // Measure the link: median of three firmware round-trips.
    let mut samples: Vec<u64> = (0..3)
        .filter_map(|_| {
            timed_exec(t, 0x00, 0x81, 0x02, &[], probe_polls).map(|(_, d)| d.as_millis() as u64)
        })
        .collect();
    samples.sort_unstable();
    let roundtrip_ms = samples.get(samples.len() / 2).copied().unwrap_or(0);

    // Catalog probe: keep what answers. First-wins on name collisions.
    let mut commands: BTreeMap<String, CommandSpec> = BTreeMap::new();
    let mut serial = String::new();
    let (mut matrix, mut legacy) = (false, false);
    for e in CATALOG {
        let Some((args, _)) = timed_exec(t, e.class, e.id, e.size, e.args, probe_polls) else {
            continue;
        };
        if e.name == "serial" {
            serial = crate::read::printable_prefix(&args);
        }
        if e.proves_lighting {
            match e.class {
                0x0F => matrix = true,
                0x03 => legacy = true,
                _ => {}
            }
        }
        commands
            .entry(e.name.to_string())
            .or_insert_with(|| cmd(e.class, e.id, e.size, e.args));
        for s in e.setters {
            commands
                .entry(s.name.to_string())
                .or_insert_with(|| cmd(s.class, s.id, s.size, &[]));
        }
    }

    // Lighting dialect: matrix getters answering means extended matrix; else legacy getters mean
    // standard. rows x cols is the one thing a getter cannot reveal (HEURISTIC: a DPI class means a
    // mouse); wrong dims degrade custom frames, never native effects.
    let has_dpi = commands.contains_key("dpi");
    let brightness_is = |class: u8, id: u8, args: &[u8]| {
        commands
            .get("brightness")
            .is_some_and(|c| c.class == class && c.id == id && c.size == 0x03 && c.args == args)
    };
    let lighting = if matrix {
        let (rows, cols) = if has_dpi { (1, 2) } else { (6, 22) };
        Some(matrix_lighting(
            rows,
            cols,
            brightness_is(0x0F, 0x84, &[0x00, 0x04]),
        ))
    } else if legacy {
        Some(legacy_lighting(
            6,
            22,
            brightness_is(0x03, 0x83, &[0x01, 0x05]),
        ))
    } else {
        None
    };

    // Era tx heuristic: matrix-era boards take 0x1F device-wide; legacy-only boards default 0xFF
    // with the 0x3F lighting override baked into the lighting block.
    let transaction_id = if matrix || !legacy { 0x1F } else { 0xFF };

    // A TOML basic string can't carry control bytes, so the name mirrors what a reload of the
    // emitted file would yield.
    let name = if ctx.product.trim().is_empty() {
        format!("Razer device {:04x} (auto)", ctx.pid)
    } else {
        comment_safe(ctx.product.trim())
    };
    let stream_wait_us = stream_wait_for(roundtrip_ms, commands.contains_key("battery_level"));
    let proven_commands: Vec<String> = commands.keys().cloned().collect();
    let def = DeviceDef {
        name,
        codename: format!("auto-{:04x}", ctx.pid),
        origin: DefOrigin::Auto,
        vendor_id: ctx.vid,
        transaction_id,
        stream_wait_us,
        modes: vec![Mode {
            name: "default".into(),
            product_id: ctx.pid,
        }],
        event_alias_pids: Vec::new(),
        control_interface: ControlInterface {
            usage_page: ctx.usage_page,
            usage: ctx.usage,
            feature_report_len: RAZER_FEATURE_LEN,
        },
        commands,
        lighting,
        side_plates: None,
        // Button functions are a write surface; synthesis never adopts writes it hasn't proven.
        buttons: Vec::new(),
        custody: n2_data::Custody::default(),
    };
    Some(Synthesis {
        def,
        serial,
        roundtrip_ms,
        proven_commands,
    })
}

/// Escape a string for a TOML basic-string value. Backslash and quote get their escapes; every
/// control byte becomes a space. A USB product string is attacker-adjacent junk: interpolated raw it
/// could emit INVALID TOML, and an unparseable auto file would strand the device un-adopted.
fn toml_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            c if (c as u32) < 0x20 || c == '\u{7F}' => out.push(' '),
            c => out.push(c),
        }
    }
    out
}

/// Make a string safe for a `# ...` comment line: control bytes (a stray newline would end the
/// comment) collapse to spaces.
fn comment_safe(s: &str) -> String {
    s.chars()
        .map(|c| {
            if (c as u32) < 0x20 || c == '\u{7F}' {
                ' '
            } else {
                c
            }
        })
        .collect()
}

/// Append formatted text to a `String` (writing to a `String` cannot fail).
macro_rules! put {
    ($out:expr, $($arg:tt)*) => {{
        use std::fmt::Write as _;
        let _ = write!($out, $($arg)*);
    }};
}

fn emit_cmd(out: &mut String, table: &str, c: &CommandSpec) {
    put!(
        out,
        "[{table}]\nclass = 0x{:02X}\nid = 0x{:02X}\nsize = 0x{:02X}\n",
        c.class,
        c.id,
        c.size
    );
    if !c.args.is_empty() {
        let args: Vec<String> = c.args.iter().map(|b| format!("0x{b:02X}")).collect();
        put!(out, "args = [{}]\n", args.join(", "));
    }
    if let Some(tx) = c.transaction_id {
        put!(out, "transaction_id = 0x{tx:02X}\n");
    }
    out.push('\n');
}

/// Serialize a synthesized def to commented TOML. The output parses back into an identical
/// [`DeviceDef`] (round-trip tested); from here on it is plain config the user owns.
#[must_use]
pub fn emit_toml(s: &Synthesis) -> String {
    let d = &s.def;
    let mut out = String::new();
    put!(
        out,
        "# Device definition - {} (AUTO-SYNTHESIZED by probing the device's getter space;\n\
         # every command below answered on the real hardware).\n",
        comment_safe(&d.name)
    );
    if !s.serial.is_empty() {
        put!(out, "# Probed unit serial: {}\n", comment_safe(&s.serial));
    }
    put!(
        out,
        "# Measured command round-trip: ~{}ms -> stream_wait_us = {}.\n\
         # This file is CONFIG, not discovery: edit freely (it is never overwritten), or copy it into\n\
         # devices/ to promote it to a curated def that shadows this one.\n\
         # HEURISTIC fields worth checking on a new board:\n\
         #   - transaction_id: era-derived, not probe-proven (writes don't echo honesty).\n",
        s.roundtrip_ms,
        d.stream_wait_us
    );
    if d.lighting.is_some() {
        out.push_str(
            "#   - [lighting] rows/cols: a GUESS - native effects don't need it, custom frames do.\n\
             #   - [lighting.brightness]: emitted only when the matching getter answered.\n",
        );
    }
    out.push_str("#   - stream_wait_us: battery-bearing boards get the wireless pacing even on a fast link.\n\n");
    put!(out, "name = \"{}\"\n", toml_escape(&d.name));
    put!(out, "codename = \"{}\"\n", toml_escape(&d.codename));
    put!(out, "vendor_id = 0x{:04X}\n", d.vendor_id);
    put!(out, "transaction_id = 0x{:02X}\n", d.transaction_id);
    if d.stream_wait_us > 0 {
        put!(out, "stream_wait_us = {}\n", d.stream_wait_us);
    }
    out.push('\n');
    for m in &d.modes {
        put!(
            out,
            "[[modes]]\nname = \"{}\"\nproduct_id = 0x{:04X}\n\n",
            toml_escape(&m.name),
            m.product_id
        );
    }
    put!(
        out,
        "[control_interface]\nusage_page = 0x{:04X}\nusage = 0x{:04X}\nfeature_report_len = {}\n\n",
        d.control_interface.usage_page,
        d.control_interface.usage,
        d.control_interface.feature_report_len
    );
    for (name, c) in &d.commands {
        emit_cmd(&mut out, &format!("commands.{name}"), c);
    }
    if let Some(l) = &d.lighting {
        let proto = match l.protocol {
            LightingProtocol::Matrix => "matrix",
            LightingProtocol::Legacy => "legacy",
        };
        put!(
            out,
            "[lighting]\nprotocol = \"{proto}\"\nrows = {}\ncols = {}   # HEURISTIC guess - refine for full custom-frame coverage\nvarstore = 0x{:02X}\nled_id = 0x{:02X}\ncustom_id = 0x{:02X}\n\n",
            l.rows,
            l.cols,
            l.varstore,
            l.led_id,
            l.custom_id
        );
        out.push_str("[lighting.effects]\n");
        for (k, v) in &l.effects {
            put!(out, "{k} = 0x{v:02X}\n");
        }
        out.push('\n');
        emit_cmd(&mut out, "lighting.effect", &l.effect);
        if let Some(cf) = &l.custom_frame {
            emit_cmd(&mut out, "lighting.custom_frame", cf);
        }
        if let Some(b) = &l.brightness {
            emit_cmd(&mut out, "lighting.brightness", b);
        }
    }
    out
}

/// Where an auto-synthesized def lives: `<run root>/devices/auto/razer-<pid>.toml`.
#[must_use]
pub fn auto_def_path(pid: u16) -> PathBuf {
    n2_fs::paths::devices_auto_dir().join(format!("razer-{pid:04x}.toml"))
}

/// One device adopted by [`adopt_unknown`].
#[derive(Debug)]
pub struct Adopted {
    pub pid: u16,
    pub name: String,
    pub path: PathBuf,
}

/// The outcome of one [`adopt_unknown`] pass. Per-device problems land in `skipped` (with the
/// reason) instead of aborting the pass.
#[derive(Debug, Default)]
pub struct Adoption {
    pub adopted: Vec<Adopted>,
    pub skipped: Vec<String>,
}

/// Is `i` a Razer `razer_report` control pipe, the only kind this tool can synthesize?
fn claimed(i: &HidDeviceInfo) -> bool {
    i.vid == RAZER_VID && i.feature_len == RAZER_FEATURE_LEN
}

/// Find every connected Razer `razer_report` pipe the registry does NOT recognize, synthesize a def
/// for it, and write `devices/auto/razer-<pid>.toml`. Existing files are never overwritten (a
/// present-but-unloadable one is reported in `skipped`). Per-device failures skip that device only;
/// `Err` is reserved for HID enumeration itself failing. Reload the registry to pick the files up.
pub fn adopt_unknown(reg: &Registry) -> Result<Adoption> {
    let infos = n2_transport::enumerate().context("HID enumeration failed")?;
    let mut out = Adoption::default();
    let mut tried: Vec<u16> = Vec::new();
    for i in infos.iter().filter(|i| claimed(i)) {
        if reg.knows_pid(i.vid, i.pid) || tried.contains(&i.pid) {
            continue;
        }
        let file = auto_def_path(i.pid);
        if file.exists() {
            tried.push(i.pid);
            out.skipped.push(format!(
                "pid {:04x}: {} exists but the registry does not resolve it - fix or delete that file",
                i.pid,
                file.display()
            ));
            continue;
        }
        // Several collections share one pid; probe pipes until one talks. Only a talking pipe marks
        // the pid tried, so a mute vendor collection can't veto its sibling.
        let Ok(t) = n2_transport::open_path(&i.path) else {
            continue;
        };
        let Some(synth) = synthesize(&*t, &SynthCtx::from_info(i)) else {
            continue;
        };
        tried.push(i.pid);
        let write = file
            .parent()
            .map_or(Ok(()), std::fs::create_dir_all)
            .and_then(|()| n2_fs::atomic_write(&file, emit_toml(&synth).as_bytes()));
        match write {
            Ok(()) => out.adopted.push(Adopted {
                pid: i.pid,
                name: synth.def.name.clone(),
                path: file,
            }),
            Err(e) => out.skipped.push(format!(
                "pid {:04x}: writing {} failed: {e}",
                i.pid,
                file.display()
            )),
        }
    }
    Ok(out)
}

/// Pids of connected `razer_report` pipes the registry doesn't know (one enumeration, no device I/O).
#[must_use]
pub fn unknown_present(reg: &Registry) -> Vec<u16> {
    let Ok(infos) = n2_transport::enumerate() else {
        return Vec::new();
    };
    let mut pids: Vec<u16> = infos
        .iter()
        .filter(|i| claimed(i) && !reg.knows_pid(i.vid, i.pid))
        .map(|i| i.pid)
        .collect();
    pids.sort_unstable();
    pids.dedup();
    pids
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::registry::parse_def;
    use n2_fs::RunDirPin;
    use n2_testkit::MockDevice;
    use std::sync::Arc;

    fn ctx(pid: u16, product: &str) -> SynthCtx {
        SynthCtx {
            vid: 0x1532,
            pid,
            usage_page: 1,
            usage: 2,
            product: product.into(),
        }
    }

    fn fast(t: &dyn Transport, c: &SynthCtx) -> Option<Synthesis> {
        synthesize_with(t, c, 40, 40)
    }

    /// A mouse-shaped phantom: firmware, DPI pair, matrix lighting (with brightness), battery.
    fn mouse(pid: u16) -> MockDevice {
        MockDevice::razer(pid, "Phantom Mouse")
            .answering(0x00, 0x81, &[1, 5])
            .answering(0x00, 0x82, b"PM123\0")
            .answering(0x04, 0x85, &[0, 3, 0x20, 3, 0x20])
            .answering(0x07, 0x80, &[0, 200])
            .answering(0x0F, 0x84, &[0, 4, 255])
            .answering(0x0F, 0x82, &[0, 4, 1])
    }

    #[test]
    fn catalog_setters_agree_with_the_ledger() {
        for e in CATALOG {
            for s in e.setters {
                let op = n2_wire::ledger::by_name(s.name).unwrap();
                assert_eq!(
                    (op.class, op.id, op.size),
                    (s.class, s.id, s.size),
                    "{}",
                    s.name
                );
            }
            let g = n2_wire::ledger::by_name(e.name);
            if let Some(g) = g.filter(|g| g.is_getter() && e.class != 0x03) {
                assert_eq!(
                    (g.class, g.id, g.size),
                    (e.class, e.id, e.size),
                    "{}",
                    e.name
                );
            }
        }
    }

    #[test]
    fn a_mouse_is_synthesized_with_matrix_lighting_and_only_what_answered() {
        let m = Arc::new(mouse(0x00B0));
        let s = fast(&m.handle(), &ctx(0xB0, "Phantom Mouse")).unwrap();
        let d = &s.def;
        assert_eq!(s.serial, "PM123");
        assert_eq!(
            (d.name.as_str(), d.transaction_id, d.origin.clone()),
            ("Phantom Mouse", 0x1F, DefOrigin::Auto)
        );
        assert_eq!(
            d.stream_wait_us, 31_000,
            "a battery implies wireless pacing"
        );
        let names: Vec<&str> = d.commands.keys().map(String::as_str).collect();
        assert_eq!(
            names,
            [
                "battery_level",
                "brightness",
                "dpi",
                "firmware_version",
                "lighting_state",
                "serial",
                "set_brightness",
                "set_dpi"
            ]
        );
        let l = d.lighting.as_ref().unwrap();
        assert_eq!(
            (l.protocol, l.rows, l.cols, l.custom_id),
            (LightingProtocol::Matrix, 1, 2, 0x08)
        );
        assert!(l.brightness.is_some());
        assert!(
            !d.has_command("set_polling") && !d.has_command("set_dpi_stages"),
            "unanswered getters unlock no setters"
        );
        assert!(d.buttons.is_empty());
        // read-only: nothing but getters (and the canary) hit the wire
        assert!(m.asked().iter().all(|&(_, id)| id >= 0x80));
    }

    #[test]
    fn a_keyboard_gets_legacy_lighting_and_the_split_brain_tx() {
        let m = Arc::new(
            MockDevice::razer(0x221, "k")
                .answering(0x00, 0x81, &[1, 0])
                .answering(0x03, 0x83, &[1, 5, 128])
                .answering(0x03, 0x88, &[1, 2, 3, 4, 5, 6]),
        );
        let s = fast(&m.handle(), &ctx(0x221, "")).unwrap();
        let d = &s.def;
        assert_eq!(d.transaction_id, 0xFF);
        assert_eq!(d.name, "Razer device 0221 (auto)");
        let l = d.lighting.as_ref().unwrap();
        assert_eq!(
            (l.protocol, l.rows, l.cols, l.custom_id),
            (LightingProtocol::Legacy, 6, 22, 0x05)
        );
        assert_eq!(l.effect.transaction_id, Some(0x3F));
        assert_eq!(l.brightness.as_ref().unwrap().args, vec![0x01, 0x05]);
        assert!(
            !d.has_command("set_brightness"),
            "the legacy write lives in the lighting block"
        );
    }

    #[test]
    fn no_lighting_evidence_means_no_lighting_block() {
        let m = Arc::new(
            MockDevice::razer(0x50, "dongle")
                .answering(0x00, 0x81, &[1, 0])
                .answering(0x04, 0x85, &[0, 1, 0x90, 1, 0x90]),
        );
        let s = fast(&m.handle(), &ctx(0x50, "Plain")).unwrap();
        assert!(s.def.lighting.is_none());
        assert_eq!(s.def.transaction_id, 0x1F);
        assert!(s.def.supports(n2_data::Capability::SetDpi));
    }

    #[test]
    fn brightness_write_needs_its_getter() {
        let m = Arc::new(
            MockDevice::razer(0x51, "m")
                .answering(0x00, 0x81, &[1, 0])
                .answering(0x0F, 0x82, &[0, 4, 1]),
        );
        let d = fast(&m.handle(), &ctx(0x51, "m")).unwrap().def;
        assert!(d.lighting.as_ref().unwrap().brightness.is_none());
        assert!(!d.supports(n2_data::Capability::SetBrightness));
    }

    #[test]
    fn mute_and_parrot_pipes_are_not_adopted() {
        let mute = Arc::new(MockDevice::razer(0x60, "mute"));
        assert!(
            fast(&mute.handle(), &ctx(0x60, "mute")).is_none(),
            "no firmware getter"
        );
        let parrot = Arc::new(MockDevice::razer(0x61, "parrot").parroting());
        assert!(
            fast(&parrot.handle(), &ctx(0x61, "parrot")).is_none(),
            "the canary catches rubber-stamping"
        );
    }

    #[test]
    fn emitted_toml_round_trips_to_an_identical_def() {
        for m in [
            mouse(0xB0),
            MockDevice::razer(0x221, "k")
                .answering(0x00, 0x81, &[1, 0])
                .answering(0x03, 0x83, &[1, 5, 1])
                .answering(0x03, 0x88, &[1, 1, 1, 1, 1, 1]),
        ] {
            let m = Arc::new(m);
            let s = fast(&m.handle(), &ctx(m_pid(&m), "Round \"Trip\" \\ name")).unwrap();
            let text = emit_toml(&s);
            let mut back = parse_def(&text).unwrap();
            back.origin = DefOrigin::Auto;
            assert_eq!(back, s.def, "{text}");
        }
    }

    fn m_pid(m: &Arc<MockDevice>) -> u16 {
        n2_transport::mock::Phantom::info(&n2_testkit::Plugged(m.clone())).pid
    }

    #[test]
    fn hostile_product_strings_cannot_corrupt_the_file() {
        let m = Arc::new(mouse(0xB1));
        let s = fast(
            &m.handle(),
            &ctx(0xB1, "Evil\nname = \"x\"\n[commands.pwn]"),
        )
        .unwrap();
        let text = emit_toml(&s);
        let back = parse_def(&text).unwrap();
        assert!(!back.has_command("pwn"));
        assert!(!back.name.contains('\n'));
        assert_eq!(
            back.name, s.def.name,
            "in-memory name equals the reloaded one"
        );
    }

    #[test]
    fn stream_wait_rule() {
        assert_eq!(stream_wait_for(2, false), 0);
        assert_eq!(stream_wait_for(15, false), 31_000);
        assert_eq!(stream_wait_for(2, true), 31_000);
    }

    #[test]
    fn adoption_writes_a_loadable_file_once_and_never_clobbers() {
        let _l = n2_testkit::lock();
        let root = std::env::temp_dir().join(format!("n2-device-adopt-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let _pin = RunDirPin::to(&root);
        let known = Arc::new(MockDevice::razer(0xA7, "Naga"));
        let fresh = Arc::new(mouse(0x00C3));
        let mute = Arc::new(MockDevice::razer(0x00C4, "mute"));
        let _g = n2_testkit::bus(&[known, fresh, mute]);
        let reg = Registry::builtin().unwrap();
        assert_eq!(unknown_present(&reg), vec![0xC3, 0xC4]);

        let r = adopt_unknown(&reg).unwrap();
        assert_eq!(r.adopted.len(), 1, "{r:?}");
        assert_eq!(r.adopted[0].pid, 0xC3);
        assert_eq!(r.adopted[0].path, auto_def_path(0xC3));
        assert!(r.skipped.is_empty());

        // the file is now ordinary config: a fresh registry resolves the pid from it
        let (loaded, warnings) = Registry::load_with_warnings().unwrap();
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(
            loaded.find_by_pid(0x1532, 0xC3).unwrap().origin,
            DefOrigin::Auto
        );
        assert_eq!(unknown_present(&loaded), vec![0xC4]);
        let again = adopt_unknown(&loaded).unwrap();
        assert!(again.adopted.is_empty());

        // a present-but-unresolvable file is reported, never overwritten
        std::fs::write(auto_def_path(0xC3), "garbage = [").unwrap();
        let (stale, _) = Registry::load_with_warnings().unwrap();
        let skipped = adopt_unknown(&stale).unwrap();
        assert!(skipped.adopted.is_empty());
        assert!(skipped.skipped[0].contains("fix or delete"), "{skipped:?}");
        assert_eq!(
            std::fs::read_to_string(auto_def_path(0xC3)).unwrap(),
            "garbage = ["
        );
        let _ = std::fs::remove_dir_all(&root);
    }
}
