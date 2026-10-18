//! The error "tip:" handler: maps a failure to a one-line next step by its [`ErrorKind`] (never by
//! the wording of the message), and rewrites clap's usage errors into plain words.

use crate::out::error_text;
use n2_data::{ErrorKind, Subject, kind_of};

/// The next step for an error of `kind`; `None` when there is nothing useful to add.
#[must_use]
pub fn tip_for_kind(kind: ErrorKind) -> Option<&'static str> {
    Some(match kind {
        ErrorKind::Paused => "drop `safe` to let this command write to the device",
        ErrorKind::Unverified => "add `unverified` to write it anyway",
        ErrorKind::Ambiguous => "pick one with `on <pid>` (see bare `neuron2`)",
        ErrorKind::UnknownDevice => "run `neuron2 adopt` to learn it",
        ErrorKind::NotConnected => {
            "plug the device in and check bare `neuron2`; brand-new hardware is learned with `neuron2 adopt`"
        }
        ErrorKind::NoMatch => {
            "check bare `neuron2`; commands only work on devices whose definition supports them (`neuron2 info`)"
        }
        ErrorKind::VerifyFailed => {
            "the device acknowledged the write but did not keep it; replug the device and retry"
        }
        ErrorKind::NotFound(Subject::Profile) => "see `neuron2 profile` for the saved profiles",
        ErrorKind::NotFound(Subject::Look) => "see `neuron2 light look` for the saved looks",
        ErrorKind::BadInput(Subject::Key) => "see `neuron2 catalogue keys`",
        ErrorKind::BadInput(Subject::Output) => {
            "outputs look like key:ctrl+s, mouse:back, dpi:cycle (see `neuron2 catalogue`)"
        }
        ErrorKind::BadInput(Subject::Button) => "see `neuron2 bind` for this device's button ids",
        ErrorKind::BadInput(Subject::Colour) => "colours are hex, like ff8000 or #f80",
        ErrorKind::BadInput(Subject::DpiStages) => {
            "give 1 to 5 stage values, like `neuron2 dpi stages 400 800 1600`"
        }
        ErrorKind::BadInput(Subject::PollingRate) => {
            "see `neuron2 polling help` for the rates this device accepts"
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
pub fn render_error(e: &anyhow::Error) -> String {
    error_text(&modifier_words(&format!("{e:#}")), tip_for(e))
}

/// The library crates still name the old flags in their messages; the command line has words.
#[must_use]
pub fn modifier_words(text: &str) -> String {
    text.replace("pass --pid to choose", "add `on <pid>` to choose")
        .replace("(--safe)", "(`safe`)")
        .replace("--pid", "`on <pid>`")
        .replace("--allow-unverified", "`unverified`")
        .replace("--persist", "`persist`")
        .replace("--volatile", "`volatile`")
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

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn every_kind_the_commands_raise_has_its_tip() {
        for (kind, expect) in [
            (ErrorKind::Paused, "drop `safe`"),
            (ErrorKind::BadInput(Subject::Button), "neuron2 bind`"),
            (ErrorKind::Unverified, "`unverified`"),
            (ErrorKind::Ambiguous, "on <pid>"),
            (ErrorKind::NotConnected, "adopt"),
            (ErrorKind::UnknownDevice, "adopt"),
            (ErrorKind::NoMatch, "neuron2 info"),
            (ErrorKind::VerifyFailed, "replug"),
            (ErrorKind::NotFound(Subject::Profile), "neuron2 profile`"),
            (ErrorKind::NotFound(Subject::Look), "light look`"),
            (ErrorKind::BadInput(Subject::Key), "catalogue keys"),
            (ErrorKind::BadInput(Subject::Output), "key:ctrl+s"),
            (ErrorKind::BadInput(Subject::Colour), "hex"),
            (ErrorKind::BadInput(Subject::DpiStages), "1 to 5"),
            (ErrorKind::BadInput(Subject::PollingRate), "polling help"),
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
            render_error(&e),
            "error: no look named 'x'
tip: see `neuron2 light look` for the saved looks"
        );
        assert_eq!(
            render_error(&anyhow::anyhow!("odd failure")),
            "error: odd failure"
        );
    }

    #[test]
    fn library_flag_names_become_modifier_words() {
        assert_eq!(
            modifier_words("writes are paused (--safe)"),
            "writes are paused (`safe`)"
        );
        assert_eq!(
            modifier_words("several devices match (a 00a8, b 00a9); pass --pid to choose"),
            "several devices match (a 00a8, b 00a9); add `on <pid>` to choose"
        );
    }

    #[test]
    fn nearest_finds_typos_and_prefixes() {
        let names = ["battery", "brightness", "polling"];
        assert_eq!(nearest("batery", names), Some("battery"));
        assert_eq!(nearest("bright", names), Some("brightness"));
        assert_eq!(nearest("zzzzzz", names), None);
    }
}
