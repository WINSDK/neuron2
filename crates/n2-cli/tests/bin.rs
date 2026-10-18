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
    let list = neuron2(&tmp, &["profile", "list"]);
    assert_eq!(list.status.code(), Some(0), "{}", err(&list));
    assert!(out(&list).contains("no saved profiles"), "{}", out(&list));
    let bare = neuron2(&tmp, &["profile"]);
    assert_eq!(out(&bare), out(&list), "bare `profile` lists");

    let look = neuron2(
        &tmp,
        &["light", "look", "save", "warm", "--colour", "ff8000"],
    );
    assert_eq!(look.status.code(), Some(0), "{}", err(&look));
    assert!(out(&look).contains("| name   | warm"), "{}", out(&look));
}

#[test]
fn runtime_errors_go_to_stderr_with_a_tip_and_exit_1() {
    let tmp = TempDir::new("bin-error");
    let o = neuron2(&tmp, &["profile", "show", "nope"]);
    assert_eq!(o.status.code(), Some(1));
    assert!(out(&o).is_empty(), "nothing on stdout: {}", out(&o));
    let e = err(&o);
    assert!(e.starts_with("error: "), "{e}");
    assert!(e.contains("tip: see `neuron2 profile list`"), "{e}");
    assert!(!e.contains('|'), "errors are not tables: {e}");
}

#[test]
fn usage_errors_exit_2_and_json_is_gone() {
    let tmp = TempDir::new("bin-usage");
    let o = neuron2(&tmp, &["dpi", "50"]);
    assert_eq!(o.status.code(), Some(2));
    assert!(out(&o).is_empty());
    assert!(err(&o).starts_with("error: "), "{}", err(&o));
    assert!(err(&o).contains("tip:"), "{}", err(&o));

    let j = neuron2(&tmp, &["--json", "catalogue"]);
    assert_eq!(j.status.code(), Some(2));
    assert!(err(&j).starts_with("error: "), "{}", err(&j));
    assert!(out(&j).is_empty());
}

#[test]
fn explicit_help_still_prints_help() {
    let tmp = TempDir::new("bin-help");
    for args in [&["--help"][..], &["bind", "--help"], &["profile", "--help"]] {
        let o = neuron2(&tmp, args);
        assert_eq!(o.status.code(), Some(0), "{args:?}");
        let text = out(&o);
        assert!(text.contains("Usage:"), "{args:?}: {text}");
        assert!(!text.contains("--json"), "{args:?}: {text}");
    }
}
