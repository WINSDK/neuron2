//! The error "tip:" handler: maps a failure to a one-line next step by its [`ErrorKind`] (never by
//! the wording of the message), and rewrites clap's usage errors into plain words.

use crate::out::error_text;
use n2_data::{ErrorKind, Subject, kind_of};
use std::borrow::Cow;

/// The next step for an error of `kind`; `None` when there is nothing useful to add.
#[must_use]
pub fn tip_for_kind(kind: ErrorKind) -> Option<&'static str> {
    Some(match kind {
        ErrorKind::Paused => "drop --safe to let this command write to the device",
        ErrorKind::Unverified => "pass --allow-unverified to write it anyway",
        ErrorKind::Ambiguous => "pick one with --pid <hex> (see `neuron2 list`)",
        ErrorKind::UnknownDevice => "run `neuron2 adopt` to learn it",
        ErrorKind::NotConnected => {
            "plug the device in and check `neuron2 list`; brand-new hardware is learned with `neuron2 adopt`"
        }
        ErrorKind::NoMatch => {
            "check `neuron2 list`; commands only work on devices whose definition supports them (`neuron2 info`)"
        }
        ErrorKind::VerifyFailed => {
            "the device acknowledged the write but did not keep it; replug the device and retry"
        }
        ErrorKind::NotFound(Subject::Profile) => "see `neuron2 profile list`",
        ErrorKind::NotFound(Subject::Look) => "see `neuron2 light look list`",
        ErrorKind::BadInput(Subject::Key) => "see `neuron2 catalogue keys`",
        ErrorKind::BadInput(Subject::Output) => {
            "outputs look like key:ctrl+s, mouse:back, dpi:cycle (see `neuron2 catalogue`)"
        }
        ErrorKind::BadInput(Subject::Button) => {
            "see `neuron2 bind list` for this device's button ids"
        }
        ErrorKind::BadInput(Subject::Colour) => "colours are hex, like ff8000 or #f80",
        ErrorKind::BadInput(Subject::DpiStages) => {
            "give 1 to 5 stage values, like `neuron2 dpi stages 400 800 1600`"
        }
        ErrorKind::BadInput(Subject::PollingRate) => {
            "see `neuron2 polling --help` for the rates this device accepts"
        }
        ErrorKind::Unsupported
        | ErrorKind::NotFound(_)
        | ErrorKind::BadInput(Subject::Profile | Subject::Look) => return None,
    })
}

/// The tip for `e`: from its [`ErrorKind`], or, for an operating-system "permission denied"
/// (an `io::Error` in the chain, text we do not own), how to get access on this platform.
#[must_use]
pub fn tip_for(e: &anyhow::Error) -> Option<&'static str> {
    if let Some(kind) = kind_of(e) {
        return tip_for_kind(kind);
    }
    let denied = e
        .chain()
        .filter_map(|c| c.downcast_ref::<std::io::Error>())
        .any(|io| io.kind() == std::io::ErrorKind::PermissionDenied);
    denied.then_some(if cfg!(target_os = "linux") {
        "Linux: grant your user read/write on /dev/hidraw* with a udev rule (see docs/CLI.md, Linux access)"
    } else {
        "close other tools holding the device (Synapse, other HID software) and retry"
    })
}

/// A runtime error as the text for stderr: the full chain (`{:#}`) plus its tip.
#[must_use]
pub fn render_error(e: &anyhow::Error, json: bool) -> String {
    error_text(&format!("{e:#}"), tip_for(e), json)
}

/// The closest candidate to `word` (edit distance at most 2, or a shared prefix of 3+).
#[must_use]
pub fn nearest<'a>(word: &str, candidates: impl IntoIterator<Item = &'a str>) -> Option<&'a str> {
    let w = word.to_lowercase();
    let mut best: Option<(&str, usize)> = None;
    for c in candidates {
        let d = distance(&w, &c.to_lowercase());
        let close = d <= 2 || (w.len() >= 3 && c.to_lowercase().starts_with(&w));
        if close && best.is_none_or(|(_, bd)| d < bd) {
            best = Some((c, d));
        }
    }
    best.map(|(c, _)| c)
}

fn distance(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.iter().enumerate() {
        let mut cur = vec![i + 1];
        for (j, cb) in b.iter().enumerate() {
            let sub = prev[j] + usize::from(ca != cb);
            cur.push(sub.min(prev[j + 1] + 1).min(cur[j] + 1));
        }
        prev = cur;
    }
    prev[b.len()]
}

/// Rewrites clap's `invalid value 'x' for '<ARG>': <Rust parse error>` into plain words.
#[must_use]
pub fn human_usage_line(line: &str) -> String {
    let Some(rest) = line.strip_prefix("invalid value '") else {
        return line.to_string();
    };
    let Some((value, rest)) = rest.split_once("' for '") else {
        return line.to_string();
    };
    let Some((arg, reason)) = rest.split_once("': ") else {
        return line.to_string();
    };
    let arg = arg.trim_matches(|c| matches!(c, '[' | ']' | '<' | '>'));
    let why: Cow<'_, str> = if reason.contains("invalid digit") {
        "expected a whole number".into()
    } else if reason.contains("empty string") {
        "a number is required".into()
    } else if reason.contains("too large") {
        "that number is too large".into()
    } else if reason.contains("too small") {
        "that number is too small".into()
    } else if let Some((_, range)) = reason.split_once(" is not in ") {
        match range.split_once("..=") {
            Some((lo, hi)) => format!("must be between {lo} and {hi}").into(),
            None => reason.into(),
        }
    } else {
        reason.into()
    };
    format!("'{value}' is not valid for {arg}: {why}.")
}

/// The plain lines of a rendered clap error (usage and "for more information" noise dropped).
#[must_use]
pub fn usage_lines(rendered: &str) -> Vec<String> {
    let mut lines: Vec<String> = rendered
        .lines()
        .map(|l| l.trim().trim_start_matches("error: ").to_string())
        .filter(|l| {
            !l.is_empty() && !l.starts_with("Usage:") && !l.starts_with("For more information")
        })
        .collect();
    if let Some(first) = lines.first_mut() {
        *first = human_usage_line(first);
    }
    if lines.len() > 1 && lines[0].ends_with(':') {
        let next = lines.remove(1);
        lines[0] = format!("{} {next}", lines[0]);
    }
    lines
}

/// A command line clap rejected, as stderr text. clap's own `tip:` / "similar" hints survive as
/// the tip.
#[must_use]
pub fn format_usage_error(e: &clap::Error, json: bool) -> String {
    let lines = usage_lines(&e.render().to_string());
    let (tips, body): (Vec<&String>, Vec<&String>) =
        lines.iter().partition(|l| l.starts_with("tip:"));
    let message = body
        .iter()
        .map(|s| s.as_str())
        .collect::<Vec<_>>()
        .join(" ");
    let tip = tips
        .first()
        .map(|t| t.trim_start_matches("tip:").trim().to_string());
    let tip = tip.unwrap_or_else(|| "run `neuron2 help` for usage".to_string());
    error_text(&message, Some(&tip), json)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn every_kind_the_commands_raise_has_its_tip() {
        for (kind, expect) in [
            (ErrorKind::Paused, "drop --safe"),
            (ErrorKind::BadInput(Subject::Button), "bind list"),
            (ErrorKind::Unverified, "--allow-unverified"),
            (ErrorKind::Ambiguous, "--pid"),
            (ErrorKind::NotConnected, "adopt"),
            (ErrorKind::UnknownDevice, "adopt"),
            (ErrorKind::NoMatch, "neuron2 info"),
            (ErrorKind::VerifyFailed, "replug"),
            (ErrorKind::NotFound(Subject::Profile), "profile list"),
            (ErrorKind::NotFound(Subject::Look), "look list"),
            (ErrorKind::BadInput(Subject::Key), "catalogue keys"),
            (ErrorKind::BadInput(Subject::Output), "key:ctrl+s"),
            (ErrorKind::BadInput(Subject::Colour), "hex"),
            (ErrorKind::BadInput(Subject::DpiStages), "1 to 5"),
            (ErrorKind::BadInput(Subject::PollingRate), "polling --help"),
        ] {
            let e = anyhow::Error::from(kind.error("any wording at all"));
            let tip = tip_for(&e).unwrap_or_else(|| panic!("no tip for {kind:?}"));
            assert!(tip.contains(expect), "{kind:?}: {tip}");
        }
        assert_eq!(tip_for(&anyhow::anyhow!("something unrelated")), None);
        assert_eq!(tip_for_kind(ErrorKind::Unsupported), None);
    }

    #[test]
    fn a_permission_error_from_the_os_gets_the_access_tip() {
        let io = std::io::Error::from(std::io::ErrorKind::PermissionDenied);
        let e = anyhow::Error::new(io).context("open /dev/hidraw3 failed");
        let tip = tip_for(&e).unwrap();
        assert!(tip.contains("udev") || tip.contains("Synapse"), "{tip}");
    }

    #[test]
    fn render_error_adds_the_tip() {
        let e = anyhow::Error::from(ErrorKind::NotFound(Subject::Look).error("no look named 'x'"));
        assert_eq!(
            render_error(&e, false),
            "error: no look named 'x'
tip: see `neuron2 light look list`"
        );
        assert_eq!(
            render_error(&anyhow::anyhow!("odd failure"), false),
            "error: odd failure"
        );
    }

    #[test]
    fn nearest_finds_typos_and_prefixes() {
        let names = ["battery", "brightness", "polling"];
        assert_eq!(nearest("batery", names), Some("battery"));
        assert_eq!(nearest("bright", names), Some("brightness"));
        assert_eq!(nearest("zzzzzz", names), None);
    }

    #[test]
    fn rust_parse_errors_become_plain_words() {
        assert_eq!(
            human_usage_line("invalid value 'abc' for '[VALUE]': invalid digit found in string"),
            "'abc' is not valid for VALUE: expected a whole number."
        );
        assert_eq!(
            human_usage_line("invalid value '99999' for '[VALUE]': 99999 is not in 0..=65535"),
            "'99999' is not valid for VALUE: must be between 0 and 65535."
        );
        assert_eq!(
            human_usage_line("unrecognized subcommand 'x'"),
            "unrecognized subcommand 'x'"
        );
    }

    #[test]
    fn usage_lines_drop_noise_and_join_continuations() {
        let l = usage_lines(
            "error: invalid value 'x' for '<N>': invalid digit found in string\n\nUsage: neuron2 dpi [N]\n\nFor more information, try '--help'.\n",
        );
        assert_eq!(l, vec!["'x' is not valid for N: expected a whole number."]);
    }
}
