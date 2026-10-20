//! The compiled `neuron2` binary, run as a process: exit codes, the stdout/stderr split, and the
//! ASCII fallback when stdout is a pipe. Only commands that never look at the HID bus run here, so
//! no test touches hardware.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use n2_testkit::TempDir;
use std::process::{Command, Output};

fn neuron2(run_dir: &TempDir, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_neuron2"))
        .args(args)
        .env("NEURON2_RUN_DIR", run_dir.path())
        .env_remove("NO_COLOR")
        .env_remove("NEURON2_TABLE")
        .env_remove("COLUMNS")
        .output()
        .unwrap()
}

fn out(o: &Output) -> String {
    String::from_utf8(o.stdout.clone()).unwrap()
}

fn err(o: &Output) -> String {
    String::from_utf8(o.stderr.clone()).unwrap()
}

#[test]
fn piped_output_is_ascii_tables() {
    let tmp = TempDir::new("bin-ascii");
    let o = neuron2(&tmp, &["catalogue", "mouse"]);
    assert_eq!(o.status.code(), Some(0), "{}", err(&o));
    let text = out(&o);
    assert!(text.is_ascii(), "no box glyphs on a pipe: {text}");
    assert!(text.starts_with("+-"), "{text}");
    assert!(
        text.contains("| NAME") && text.contains("mouse:back"),
        "{text}"
    );
    assert!(text.ends_with("+\n"), "{text}");
    assert!(err(&o).is_empty(), "{}", err(&o));
}

#[test]
fn unicode_can_be_forced_and_no_color_wins_over_a_terminal_guess() {
    let tmp = TempDir::new("bin-unicode");
    let o = Command::new(env!("CARGO_BIN_EXE_neuron2"))
        .args(["catalogue", "mouse"])
        .env("NEURON2_RUN_DIR", tmp.path())
        .env("NEURON2_TABLE", "unicode")
        .output()
        .unwrap();
    let text = out(&o);
    assert!(text.starts_with('╭') && text.contains("│ NAME"), "{text}");
    assert!(text.contains('╰'), "{text}");
    // the bytes are UTF-8 even on Windows: the pipe path writes them as they are
    assert!(String::from_utf8(o.stdout).is_ok());
}

#[test]
fn columns_fits_the_tables_to_the_terminal() {
    let tmp = TempDir::new("bin-columns");
    let o = Command::new(env!("CARGO_BIN_EXE_neuron2"))
        .args(["catalogue", "colours"])
        .env("NEURON2_RUN_DIR", tmp.path())
        .env("COLUMNS", "30")
        .output()
        .unwrap();
    assert!(
        out(&o).lines().all(|l| l.chars().count() <= 30),
        "{}",
        out(&o)
    );
}

#[test]
fn profile_commands_work_against_a_run_dir() {
    let tmp = TempDir::new("bin-profile");
    let list = neuron2(&tmp, &["profile"]);
    assert_eq!(list.status.code(), Some(0), "{}", err(&list));
    assert!(out(&list).contains("no saved profiles"), "{}", out(&list));
    let bare = neuron2(&tmp, &["profile", "safe"]);
    assert_eq!(out(&bare), out(&list), "bare `profile` lists");

    let look = neuron2(&tmp, &["light", "look", "save", "warm", "colour", "ff8000"]);
    assert_eq!(look.status.code(), Some(0), "{}", err(&look));
    assert!(out(&look).contains("| name   | warm"), "{}", out(&look));
}

#[test]
fn runtime_errors_go_to_stderr_with_a_tip_and_exit_1() {
    let tmp = TempDir::new("bin-error");
    let o = neuron2(&tmp, &["profile", "nope"]);
    assert_eq!(o.status.code(), Some(1));
    assert!(out(&o).is_empty(), "nothing on stdout: {}", out(&o));
    let e = err(&o);
    assert!(e.starts_with("error: "), "{e}");
    assert!(
        e.contains("tip: see `neuron2 profile` for the saved profiles"),
        "{e}"
    );
    assert!(!e.contains('|'), "errors are not tables: {e}");
}

#[test]
fn usage_errors_exit_2_and_dashes_are_gone() {
    let tmp = TempDir::new("bin-usage");
    for (args, needle) in [
        (&["dpi", "set", "50"][..], "must be between 100 and 45000"),
        (&["polling", "show"], "unknown word 'show'"),
        (&["polling", "set", "500", "--volatile"], "no dashes"),
        (&["catalogue", "--json"], "no dashes"),
        (&["batery"], "did you mean 'battery'"),
    ] {
        let o = neuron2(&tmp, args);
        assert_eq!(o.status.code(), Some(2), "{args:?}");
        assert!(out(&o).is_empty(), "{args:?}");
        let e = err(&o);
        assert!(
            e.starts_with("error: ") && e.contains("tip:"),
            "{args:?}: {e}"
        );
        assert!(e.contains(needle), "{args:?}: {e}");
    }
}

#[test]
fn help_prints_tables_and_needs_no_device() {
    let tmp = TempDir::new("bin-help");
    for args in [
        &["help"][..],
        &["polling", "help"],
        &["dpi", "help"],
        &["bind", "help"],
        &["profile", "help"],
        &["polling", "--help"],
        &["--help"],
        &["-h"],
    ] {
        let o = neuron2(&tmp, args);
        assert_eq!(o.status.code(), Some(0), "{args:?}: {}", err(&o));
        let text = out(&o);
        assert!(text.starts_with("+-"), "{args:?}: {text}");
        assert!(text.contains("| MODIFIER"), "{args:?}: {text}");
        assert!(!text.contains("Usage:"), "{args:?}: clap is gone");
    }
    let p = out(&neuron2(&tmp, &["polling", "help"]));
    assert!(
        p.contains("| VERB") && p.contains("neuron2 polling set 1000"),
        "{p}"
    );
}

#[test]
fn tall_piped_output_is_printed_whole_without_escapes_or_elision() {
    let tmp = TempDir::new("bin-tall");
    // far taller than any terminal; stdout is a pipe, so nothing pages or cuts
    let o = neuron2(&tmp, &["catalogue", "keys"]);
    assert_eq!(o.status.code(), Some(0), "{}", err(&o));
    let text = out(&o);
    assert!(text.lines().count() > 60, "a tall result: {text}");
    assert!(!text.contains('\u{1b}'), "no escape sequences: {text:?}");
    assert!(!text.contains("more row"), "no elision row: {text}");
    assert!(text.is_ascii());
    assert!(
        text.starts_with("+-"),
        "the top of the table is there: {text}"
    );
    assert!(
        text.contains("| next"),
        "and the bottom, the next table: {text}"
    );
    // the same with every modifier that used to matter
    let all = neuron2(&tmp, &["catalogue", "keys", "all"]);
    assert_eq!(out(&all), text, "`all` changes nothing on a pipe");
    // a terminal-height hint in the environment does not cut a pipe either
    let lines = Command::new(env!("CARGO_BIN_EXE_neuron2"))
        .args(["catalogue", "keys"])
        .env("NEURON2_RUN_DIR", tmp.path())
        .env("LINES", "10")
        .output()
        .unwrap();
    assert_eq!(out(&lines), text);
}
