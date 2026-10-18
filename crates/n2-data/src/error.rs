//! Error kinds: WHAT went wrong, as data, so callers (the CLI's `tip:` lines, tests) match on a
//! kind instead of on the wording of a message.
//!
//! A producing crate raises a [`KindError`] inside `anyhow` (`bail!(ErrorKind::Paused.error(..))`,
//! `ensure!(ok, ErrorKind::VerifyFailed.error(..))`, or as a `.context(..)` layer); its text is the
//! message alone, so output is unchanged. [`kind_of`] finds it again by downcast.

use std::fmt;

/// The thing a [`ErrorKind::NotFound`] or [`ErrorKind::BadInput`] is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Subject {
    Profile,
    Look,
    Key,
    /// A bind output (`key:ctrl+s`, `mouse:back`, `dpi:cycle`).
    Output,
    Button,
    Colour,
    DpiStages,
    PollingRate,
}

/// What went wrong.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorKind {
    /// Writes are paused (`--safe`).
    Paused,
    /// The device acknowledged a write but reads back something else.
    VerifyFailed,
    /// The device (its definition) cannot do what was asked.
    Unsupported,
    /// No recognized device is connected at all.
    NotConnected,
    /// Devices are connected, but none (with the requested pid) fits the command.
    NoMatch,
    /// A Razer device is connected that no definition knows yet (it can be adopted).
    UnknownDevice,
    /// Several devices fit a write and none was chosen.
    Ambiguous,
    /// A binding whose wire encoding is not hardware-verified was refused.
    Unverified,
    /// A named thing does not exist.
    NotFound(Subject),
    /// A value the user gave is not valid.
    BadInput(Subject),
}

impl ErrorKind {
    /// An error of this kind saying `message`.
    pub fn error(self, message: impl Into<String>) -> KindError {
        KindError {
            kind: self,
            message: message.into(),
        }
    }
}

/// An error carrying an [`ErrorKind`]. Displays as its message only.
#[derive(Debug)]
pub struct KindError {
    kind: ErrorKind,
    message: String,
}

impl KindError {
    #[must_use]
    pub fn kind(&self) -> ErrorKind {
        self.kind
    }
}

impl fmt::Display for KindError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for KindError {}

/// The kind of `e`: the outermost [`KindError`] in its chain, whether it is the root error or a
/// `.context(..)` layer. `None` when nothing in the chain carries a kind.
#[must_use]
pub fn kind_of(e: &anyhow::Error) -> Option<ErrorKind> {
    e.downcast_ref::<KindError>().map(KindError::kind)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use anyhow::{Context, Result, bail, ensure};

    fn paused() -> Result<()> {
        bail!(ErrorKind::Paused.error("writes are paused (--safe)"))
    }

    fn verify(ok: bool) -> Result<()> {
        ensure!(
            ok,
            ErrorKind::VerifyFailed.error(format!("VERIFY FAILED on {}", 1))
        );
        Ok(())
    }

    #[test]
    fn the_kind_survives_bail_ensure_and_context_and_the_text_is_unchanged() {
        let e = paused().unwrap_err();
        assert_eq!(kind_of(&e), Some(ErrorKind::Paused));
        assert_eq!(e.to_string(), "writes are paused (--safe)");
        let e = verify(false).context("DPI write").unwrap_err();
        assert_eq!(kind_of(&e), Some(ErrorKind::VerifyFailed));
        assert_eq!(format!("{e:#}"), "DPI write: VERIFY FAILED on 1");
        assert!(verify(true).is_ok());
        assert_eq!(kind_of(&anyhow::anyhow!("plain")), None);
    }

    #[test]
    fn a_kinded_context_wins_over_the_kind_it_wraps() {
        let inner: Result<()> = Err(ErrorKind::BadInput(Subject::Key)
            .error("unknown key 'zz'")
            .into());
        let e = inner
            .with_context(|| {
                ErrorKind::BadInput(Subject::Output).error("'zz' is not a bind output")
            })
            .unwrap_err();
        assert_eq!(kind_of(&e), Some(ErrorKind::BadInput(Subject::Output)));
        assert_eq!(
            format!("{e:#}"),
            "'zz' is not a bind output: unknown key 'zz'"
        );
        // An unkinded context leaves the inner kind visible.
        let e = paused().context("bind set").unwrap_err();
        assert_eq!(kind_of(&e), Some(ErrorKind::Paused));
    }
}
