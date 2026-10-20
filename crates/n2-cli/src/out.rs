//! Output contract shared by every command.
//!
//! A command returns an [`Out`]: a sequence of [`Table`]s. Rendering is a pure function of the
//! style and width, so output is testable without capturing stdout. Reads show their data; writes
//! show what was asked, what the device reports afterwards, and whether the two agree, so a script
//! never has to guess whether an edit landed. Errors go to stderr as `error:` / `tip:` lines and are
//! never tables.

use crate::table::{Style, Table, render_all};

/// One command's result: tables printed in order.
#[derive(Debug, Default)]
pub struct Out {
    pub tables: Vec<Table>,
}

impl Out {
    #[must_use]
    pub fn new() -> Self {
        Out::default()
    }

    /// A result of one table.
    #[must_use]
    pub fn one(table: Table) -> Self {
        Out {
            tables: vec![table],
        }
    }

    /// Append a table.
    #[must_use]
    pub fn with(mut self, table: Table) -> Self {
        self.tables.push(table);
        self
    }

    pub fn push(&mut self, table: Table) {
        self.tables.push(table);
    }

    /// Append every table of `other`.
    pub fn extend(&mut self, other: Out) {
        self.tables.extend(other.tables);
    }

    /// Append a NOTE table when there is anything to say.
    pub fn notes(&mut self, title: &str, notes: &[String]) {
        if notes.is_empty() {
            return;
        }
        let mut t = Table::new(&["NOTE"]).title(title);
        for n in notes {
            t.push([n.as_str()]);
        }
        self.tables.push(t);
    }

    /// The text for stdout (no trailing newline).
    #[must_use]
    pub fn render(&self, style: Style, max_width: Option<usize>) -> String {
        render_all(&self.tables, style, max_width)
    }

    /// The plain ASCII rendering with no width limit: what tests assert on.
    #[cfg(test)]
    #[must_use]
    pub fn ascii(&self) -> String {
        self.render(Style::Ascii, None)
    }
}

/// One line of a write's report.
pub struct Change {
    pub field: String,
    /// The value before the write, when it could be read.
    pub was: Option<String>,
    /// What was asked for.
    pub requested: String,
    /// What the device reports afterwards.
    pub now: String,
    pub ok: bool,
}

impl Change {
    pub fn new(
        field: impl Into<String>,
        was: Option<String>,
        requested: impl Into<String>,
        now: impl Into<String>,
        ok: bool,
    ) -> Self {
        Change {
            field: field.into(),
            was,
            requested: requested.into(),
            now: now.into(),
            ok,
        }
    }
}

/// The table every write prints: field, previous value, requested value, value read back, verdict.
#[must_use]
pub fn change_table(title: &str, changes: &[Change]) -> Table {
    let mut t = Table::new(&["FIELD", "WAS", "REQUESTED", "NOW", "RESULT"]).title(title);
    for c in changes {
        t.push([
            c.field.as_str(),
            c.was.as_deref().unwrap_or("?"),
            c.requested.as_str(),
            c.now.as_str(),
            if c.ok { "verified" } else { "MISMATCH" },
        ]);
    }
    t
}

/// Render an error for stderr: `error: ...` plus an optional `tip: ...` line.
#[must_use]
pub fn error_text(message: &str, tip: Option<&str>) -> String {
    match tip {
        Some(t) => format!("error: {message}\ntip: {t}"),
        None => format!("error: {message}"),
    }
}

/// `1234 -> "1234"`, hex pid as the CLI prints and accepts it: four lowercase digits.
#[must_use]
pub fn pid_hex(pid: u16) -> String {
    format!("{pid:04x}")
}

/// A cell holding a comma-separated list, broken into lines of about `width` columns (a line
/// that continues ends in a comma).
#[must_use]
pub fn list_block(items: &[&str], width: usize) -> String {
    let mut lines: Vec<String> = Vec::new();
    let last = items.len().saturating_sub(1);
    for (i, item) in items.iter().enumerate() {
        let piece = if i == last {
            (*item).to_string()
        } else {
            format!("{item},")
        };
        match lines.last_mut() {
            Some(l) if l.chars().count() + 1 + piece.chars().count() <= width => {
                l.push(' ');
                l.push_str(&piece);
            }
            _ => lines.push(piece),
        }
    }
    lines.join("\n")
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn errors_carry_a_tip_line() {
        assert_eq!(error_text("boom", None), "error: boom");
        assert_eq!(error_text("boom", Some("try x")), "error: boom\ntip: try x");
    }

    #[test]
    fn pid_is_four_hex_digits() {
        assert_eq!(pid_hex(0xa8), "00a8");
    }

    #[test]
    fn change_table_reports_the_verdict() {
        let t = change_table(
            "dpi",
            &[
                Change::new("dpi", Some("800".into()), "1600", "1600", true),
                Change::new("other", None, "1", "2", false),
            ],
        );
        let s = Out::one(t).ascii();
        assert!(
            s.contains("| FIELD | WAS | REQUESTED | NOW  | RESULT   |"),
            "{s}"
        );
        assert!(
            s.contains("| dpi   | 800 | 1600      | 1600 | verified |"),
            "{s}"
        );
        assert!(
            s.contains("| other | ?   | 1         | 2    | MISMATCH |"),
            "{s}"
        );
    }

    #[test]
    fn notes_are_skipped_when_empty() {
        let mut o = Out::new();
        o.notes("notes", &[]);
        assert!(o.tables.is_empty());
        o.notes("notes", &["careful".to_string()]);
        assert!(o.ascii().contains("| careful |"));
    }

    #[test]
    fn list_blocks_break_between_items() {
        assert_eq!(list_block(&["aa", "bb", "cc"], 6), "aa,\nbb, cc");
        assert_eq!(list_block(&["aa"], 6), "aa");
        assert_eq!(list_block(&[], 5), "");
    }
}
