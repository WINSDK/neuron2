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

    /// Like [`Out::render`], but when `height` is known and the output is taller than the
    /// terminal (less two lines), keep the bottom visible: the longest tables lose their top rows
    /// to one `… N more rows (add: all)` row each. The `next` table is never cut, and title and
    /// header rows always stay.
    #[must_use]
    pub fn render_fit(
        &self,
        style: Style,
        max_width: Option<usize>,
        height: Option<usize>,
    ) -> String {
        let Some(budget) = height.map(|h| h.saturating_sub(2)).filter(|&b| b > 0) else {
            return self.render(style, max_width);
        };
        let lines = |ts: &[Table]| {
            ts.iter()
                .map(|t| t.render(style, max_width).lines().count())
                .sum::<usize>()
                + ts.len().saturating_sub(1)
        };
        let mut tables = self.tables.clone();
        let mut keep: Vec<usize> = tables.iter().map(Table::row_count).collect();
        loop {
            let total = lines(&tables);
            if total <= budget {
                break;
            }
            let Some(i) = (0..tables.len())
                .filter(|&i| tables[i].title_text() != Some(crate::help::NEXT_TITLE) && keep[i] > 1)
                .max_by_key(|&i| tables[i].render(style, max_width).lines().count())
            else {
                break;
            };
            keep[i] -= (total - budget).clamp(1, keep[i] - 1);
            tables[i] = self.tables[i].elided(keep[i]);
        }
        render_all(&tables, style, max_width)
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

    fn tall() -> Out {
        let mut big = Table::new(&["N", "WHAT"]).title("big");
        for i in 0..60 {
            big.push([i.to_string(), format!("row {i}")]);
        }
        let mut small = Table::new(&["K"]).title("small");
        small.push(["only"]);
        let next = crate::help::next_table(&[
            ("neuron2 a".to_string(), "first".to_string()),
            ("neuron2 a help".to_string(), "second".to_string()),
        ]);
        Out::one(big).with(small).with(next)
    }

    fn line_count(s: &str) -> usize {
        s.lines().count()
    }

    #[test]
    fn output_that_fits_the_height_is_unchanged() {
        let o = tall();
        let full = o.render(Style::Ascii, None);
        assert_eq!(o.render_fit(Style::Ascii, None, Some(500)), full);
        assert_eq!(
            o.render_fit(Style::Ascii, None, None),
            full,
            "unknown height is unlimited"
        );
    }

    #[test]
    fn slightly_too_tall_cuts_only_what_is_needed() {
        let o = tall();
        let full = line_count(&o.render(Style::Ascii, None));
        let s = o.render_fit(Style::Ascii, None, Some(full - 3));
        assert!(line_count(&s) <= full - 5, "fits height - 2: {s}");
        assert!(s.contains("more rows (add: all)"), "{s}");
        assert!(
            crate::testing::has_row(&s, &["59", "row 59"]),
            "the bottom stays: {s}"
        );
        assert!(
            !crate::testing::has_row(&s, &["0", "row 0"]),
            "the top went: {s}"
        );
        assert!(
            s.contains("| big") && s.contains("| WHAT"),
            "title and header stay: {s}"
        );
        assert!(s.contains("| only"), "short tables are untouched: {s}");
    }

    #[test]
    fn far_too_tall_keeps_the_next_table_whole() {
        let o = tall();
        let s = o.render_fit(Style::Ascii, None, Some(12));
        let next = o.tables[2].render(Style::Ascii, None);
        assert!(s.ends_with(&next), "next is intact and last: {s}");
        assert!(s.contains("more rows (add: all)"), "{s}");
        assert!(crate::testing::has_row(&s, &["59", "row 59"]), "{s}");
        // as small as it can get: title, header, the note row and one real row
        assert!(
            line_count(&s) < line_count(&o.render(Style::Ascii, None)) / 2,
            "{s}"
        );
    }

    #[test]
    fn the_elision_row_reads_in_unicode_and_ascii() {
        let o = tall();
        let u = o.render_fit(Style::Unicode, None, Some(20));
        assert!(
            u.contains("… ") && u.contains("more rows (add: all)"),
            "{u}"
        );
        let a = o.render_fit(Style::Ascii, None, Some(20));
        assert!(a.is_ascii() && a.contains("... "), "{a}");
    }

    #[test]
    fn a_pipe_or_all_gets_everything() {
        use crate::table::height_for;
        let o = tall();
        let full = o.render(Style::Ascii, None);
        // a pipe has no height, whatever LINES says
        assert_eq!(height_for(Some("10"), false, Some(10)), None);
        assert_eq!(
            o.render_fit(Style::Ascii, None, height_for(Some("10"), false, None)),
            full
        );
        // `all` means the caller passes no height
        assert_eq!(o.render_fit(Style::Ascii, None, None), full);
        // on a terminal: the console wins over LINES; LINES alone works; nothing is unlimited
        assert_eq!(height_for(Some("30"), true, Some(40)), Some(40));
        assert_eq!(height_for(Some("30"), true, None), Some(30));
        assert_eq!(height_for(Some("junk"), true, None), None);
        assert_eq!(height_for(None, true, None), None);
    }

    #[test]
    fn list_blocks_break_between_items() {
        assert_eq!(list_block(&["aa", "bb", "cc"], 6), "aa,\nbb, cc");
        assert_eq!(list_block(&["aa"], 6), "aa");
        assert_eq!(list_block(&[], 5), "");
    }
}
