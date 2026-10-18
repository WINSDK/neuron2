#![allow(clippy::expect_used)]

//! Shared fixtures for tests: the built-in Naga definition (trimmed to one button), a phantom
//! device that behaves like it, and a command runner.

use crate::cli::Cli;
use crate::cmd::{Ctx, dispatch};
use crate::out::Out;
use clap::Parser as _;
use n2_data::DeviceDef;
use n2_device::{Registry, builtin_def};
use n2_testkit::MockDevice;

pub const NAGA_PID: u16 = 0xa7;
/// The one button the trimmed definition keeps (its factory key is `1`, usage 0x1e).
pub const BUTTON: u8 = 0x40;
pub const BUTTON_STOCK: u8 = 0x1e;

/// The curated Naga V2 Pro definition with a single listed button, so the phantom's one button
/// register is faithful for every button the definition names.
pub fn naga_def() -> DeviceDef {
    let mut d = builtin_def("naga").expect("the built-in naga definition parses");
    d.buttons.truncate(1);
    d
}

/// A phantom Naga: 800 DPI, 1000 Hz, a two-stage table, 50% brightness, 80% battery, firmware
/// mode, factory button. Every writable register is stateful, so writes become visible to their
/// getters and read-back verification can pass; DPI, stages and brightness are kept per plane and
/// buttons per `[profile, button, shift]`, like the firmware.
pub fn naga_phantom() -> MockDevice {
    let stages = |plane: u8| {
        [
            plane, 1, 2, 1, 0x01, 0x90, 0x01, 0x90, 0, 0, 2, 0x03, 0x20, 0x03, 0x20, 0, 0,
        ]
    };
    let mut m = MockDevice::razer(NAGA_PID, "Test Naga")
        .answering(0x00, 0x81, &[1, 2])
        .answering(0x00, 0x84, &[0x00, 0x00])
        .stateful((0x00, 0x04), (0x00, 0x84))
        .answering(0x00, 0x85, &[1])
        .stateful((0x00, 0x05), (0x00, 0x85))
        .stateful_keyed((0x04, 0x05), (0x04, 0x85), 1)
        .stateful_keyed((0x04, 0x06), (0x04, 0x86), 1)
        .answering(0x04, 0x83, &stages(0))
        .stateful_keyed((0x0f, 0x04), (0x0f, 0x84), 2)
        .answering(0x0f, 0x82, &[0, 4, 0])
        .stateful((0x0f, 0x02), (0x0f, 0x82))
        .answering(0x0f, 0x03, &[])
        .stateful_keyed((0x02, 0x0c), (0x02, 0x8c), 3)
        .seeding(
            (0x02, 0x8c),
            &[0, BUTTON, 0, 2, 1, 0, BUTTON_STOCK, 0, 0, 0],
        )
        .answering(0x07, 0x80, &[0, 204])
        .answering(0x07, 0x84, &[0, 0]);
    for plane in [0u8, 1] {
        m = m
            .seeding((0x04, 0x85), &[plane, 0x03, 0x20, 0x03, 0x20, 0, 0])
            .seeding((0x04, 0x86), &stages(plane))
            .seeding((0x0f, 0x84), &[plane, 4, 128]);
    }
    m
}

/// Parse `args` like the real command line, run the command against `reg` and render it the way
/// `main` does, with ASCII borders and no width limit so assertions are stable.
#[allow(dead_code)]
pub fn run_text(reg: &Registry, args: &[&str]) -> anyhow::Result<String> {
    run_cmd(reg, args).map(|o| o.ascii())
}

/// Parse `args` like the real command line and run the command against `reg`.
pub fn run_cmd(reg: &Registry, args: &[&str]) -> anyhow::Result<Out> {
    let cli = Cli::try_parse_from(std::iter::once("neuron2").chain(args.iter().copied()))
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    dispatch(cli.cmd, &Ctx { reg, pid: cli.pid })
}

pub use n2_testkit::TempDir;

/// The cells of every table row in rendered ASCII `text`, trimmed: `| a | b |` becomes `["a", "b"]`.
/// Border lines are skipped, so assertions do not depend on column widths.
pub fn rows(text: &str) -> Vec<Vec<String>> {
    text.lines()
        .filter(|l| l.starts_with('|'))
        .map(|l| {
            l.trim_matches('|')
                .split('|')
                .map(|c| c.trim().to_string())
                .collect()
        })
        .collect()
}

/// Whether some row of `text` has exactly these cells.
pub fn has_row(text: &str, cells: &[&str]) -> bool {
    rows(text)
        .iter()
        .any(|r| r.iter().map(String::as_str).eq(cells.iter().copied()))
}

/// Cell `i` of a row, or `""` when the row is shorter (title and note rows have one cell).
pub fn cell(r: &[String], i: usize) -> &str {
    r.get(i).map_or("", String::as_str)
}
