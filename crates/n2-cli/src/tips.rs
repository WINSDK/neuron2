//! The error "tip:" handler: maps a failure to a one-line next step, and rewrites clap's usage
//! errors into plain words. Pure data in, text out.

use crate::out::error_text;
use std::borrow::Cow;

/// `(needle, tip)`, matched case-insensitively against the full error chain; first hit wins.
const TIPS: &[(&str, &str)] = &[
    (
        "writes paused",
        "drop --safe to let this command write to the device",
    ),
    (
        "writes are paused",
        "drop --safe to let this command write to the device",
    ),
    (
        "not hardware-verified",
        "pass --allow-unverified to write it anyway",
    ),
    (
        "several devices match",
        "pick one with --pid <hex> (see `neuron2 list`)",
    ),
    ("is not known yet", "run `neuron2 adopt` to learn it"),
    (
        "no recognized razer device",
        "plug the device in and check `neuron2 list`; brand-new hardware is learned with `neuron2 adopt`",
    ),
    (
        "no connected device",
        "check `neuron2 list`; commands only work on devices whose definition supports them (`neuron2 info`)",
    ),
    (
        "verify failed",
        "the device acknowledged the write but did not keep it; replug the device and retry",
    ),
    (
        "access is denied",
        "close other tools holding the device (Synapse, other HID software) and retry",
    ),
    (
        "permission denied",
        "Linux: grant your user read/write on /dev/hidraw* with a udev rule (see docs/CLI.md, Linux access)",
    ),
    (
        "not implemented yet",
        "this build's device layer is incomplete; update neuron2",
    ),
    ("no profile named", "see `neuron2 profile list`"),
    ("no look named", "see `neuron2 light look list`"),
    ("not a key", "see `neuron2 catalogue keys`"),
    (
        "not a bind output",
        "outputs look like key:ctrl+s, mouse:back, dpi:cycle (see `neuron2 catalogue`)",
    ),
    (
        "has no button",
        "see `neuron2 bind list` for this device's button ids",
    ),
    (
        "is not on",
        "see `neuron2 bind list` for this device's button ids",
    ),
    ("not a colour", "colours are hex, like ff8000 or #f80"),
    (
        "dpi stages need",
        "give 1 to 5 stage values, like `neuron2 dpi stages 400 800 1600`",
    ),
    (
        "polling rate",
        "see `neuron2 polling --help` for the rates this device accepts",
    ),
];

/// The tip for an error whose full chain (`{:#}`) is `chain`.
#[must_use]
pub fn tip_for(chain: &str) -> Option<&'static str> {
    let lower = chain.to_lowercase();
    TIPS.iter()
        .find(|(needle, _)| lower.contains(needle))
        .map(|(_, tip)| *tip)
}

/// A runtime error as the text for stderr.
#[must_use]
pub fn render_error(chain: &str, json: bool) -> String {
    error_text(chain, tip_for(chain), json)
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
    fn tips_match_the_messages_the_commands_emit() {
        for (msg, expect) in [
            ("writes paused", "drop --safe"),
            ("button 9 is not on Naga (buttons: 5, 6)", "bind list"),
            (
                "button 5 = mouse:left not hardware-verified",
                "--allow-unverified",
            ),
            ("several devices match; pass --pid", "--pid"),
            ("no recognized Razer device connected", "adopt"),
            ("VERIFY FAILED on DPI: wrote 800", "replug"),
            ("Permission denied (os error 13)", "udev"),
            ("no profile named 'x'", "profile list"),
            ("'zz' is not a key", "catalogue keys"),
            ("device 00a8 has no button 0x99", "bind list"),
        ] {
            let tip = tip_for(msg).unwrap_or_else(|| panic!("no tip for {msg}"));
            assert!(tip.contains(expect), "{msg}: {tip}");
        }
        assert_eq!(tip_for("something unrelated"), None);
    }

    #[test]
    fn render_error_adds_the_tip() {
        assert_eq!(
            render_error("no look named 'x'", false),
            "error: no look named 'x'\ntip: see `neuron2 light look list`"
        );
        assert_eq!(render_error("odd failure", false), "error: odd failure");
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
