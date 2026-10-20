//! A small box-drawing table renderer: the only way `neuron2` prints a result.
//!
//! A [`Table`] has an optional title row, a header row and body rows; each column is left or right
//! aligned and either wraps or truncates when the terminal is narrower than the table. Several
//! tables render in sequence, separated by a blank line. Two border styles exist: rounded Unicode
//! (`╭─┬─╮`) for a terminal, plain ASCII (`+-+-+`) when stdout is piped, `NO_COLOR` is set or
//! `TERM=dumb`, so scripts never receive box glyphs.
//!
//! Width is counted in terminal columns: wide CJK and emoji ranges take two, combining marks and
//! zero-width characters none. That is an approximation, not a full Unicode width table.

use std::io::IsTerminal as _;

/// Horizontal placement of a column's cells.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Align {
    Left,
    Right,
}

/// What a column does with a cell wider than its share of the terminal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Overflow {
    /// Break onto more lines (nothing is lost).
    Wrap,
    /// Cut the cell and end it with an ellipsis.
    Truncate,
}

/// Which characters draw the borders.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Style {
    Unicode,
    Ascii,
}

struct Glyphs {
    tl: char,
    tr: char,
    bl: char,
    br: char,
    h: char,
    v: char,
    top: char,
    bottom: char,
    left: char,
    right: char,
    cross: char,
    ellipsis: &'static str,
}

impl Style {
    fn glyphs(self) -> Glyphs {
        match self {
            Style::Unicode => Glyphs {
                tl: '╭',
                tr: '╮',
                bl: '╰',
                br: '╯',
                h: '─',
                v: '│',
                top: '┬',
                bottom: '┴',
                left: '├',
                right: '┤',
                cross: '┼',
                ellipsis: "…",
            },
            Style::Ascii => Glyphs {
                tl: '+',
                tr: '+',
                bl: '+',
                br: '+',
                h: '-',
                v: '|',
                top: '+',
                bottom: '+',
                left: '+',
                right: '+',
                cross: '+',
                ellipsis: "...",
            },
        }
    }
}

/// The style for the given environment: Unicode only on a terminal that has not asked for plain
/// output. `NEURON2_TABLE=unicode|ascii` overrides the guess.
#[must_use]
pub fn style_for(
    is_terminal: bool,
    no_color: Option<&str>,
    term: Option<&str>,
    forced: Option<&str>,
) -> Style {
    match forced.map(str::to_ascii_lowercase).as_deref() {
        Some("unicode") => return Style::Unicode,
        Some("ascii") => return Style::Ascii,
        _ => {}
    }
    let plain = no_color.is_some_and(|v| !v.is_empty()) || term == Some("dumb");
    if is_terminal && !plain {
        Style::Unicode
    } else {
        Style::Ascii
    }
}

/// The style for this process's stdout and environment.
#[must_use]
pub fn detect_style() -> Style {
    style_for(
        std::io::stdout().is_terminal(),
        std::env::var("NO_COLOR").ok().as_deref(),
        std::env::var("TERM").ok().as_deref(),
        std::env::var("NEURON2_TABLE").ok().as_deref(),
    )
}

/// The width to fit tables to: a sane `COLUMNS`, or `None` (do not wrap).
#[must_use]
pub fn width_from(columns: Option<&str>) -> Option<usize> {
    columns
        .and_then(|c| c.trim().parse::<usize>().ok())
        .filter(|&w| w >= 20)
}

/// The width to fit to: `COLUMNS` when sane; else, on a terminal, the console window's width
/// (Windows) or 100; else `None` (piped output is not wrapped).
#[must_use]
pub fn width_for(
    columns: Option<&str>,
    is_terminal: bool,
    console: Option<usize>,
) -> Option<usize> {
    width_from(columns).or_else(|| is_terminal.then(|| console.unwrap_or(100)))
}

/// The width of this process's terminal.
#[must_use]
pub fn detect_width() -> Option<usize> {
    let is_terminal = std::io::stdout().is_terminal();
    width_for(
        std::env::var("COLUMNS").ok().as_deref(),
        is_terminal,
        if is_terminal {
            console_size().map(|(w, _)| w)
        } else {
            None
        },
    )
}

#[cfg(windows)]
fn console_size() -> Option<(usize, usize)> {
    use windows_sys::Win32::System::Console::{
        CONSOLE_SCREEN_BUFFER_INFO, GetConsoleScreenBufferInfo, GetStdHandle, STD_OUTPUT_HANDLE,
    };
    // SAFETY: a read-only query on this process's own stdout handle; the info struct is plain
    // data that the call fills in, and a failed call is reported as zero.
    let info = unsafe {
        let mut info: CONSOLE_SCREEN_BUFFER_INFO = std::mem::zeroed();
        if GetConsoleScreenBufferInfo(GetStdHandle(STD_OUTPUT_HANDLE), &raw mut info) == 0 {
            return None;
        }
        info
    };
    let w = i32::from(info.srWindow.Right) - i32::from(info.srWindow.Left) + 1;
    let h = i32::from(info.srWindow.Bottom) - i32::from(info.srWindow.Top) + 1;
    Some((usize::try_from(w).ok()?, usize::try_from(h).ok()?)).filter(|&(w, h)| w >= 20 && h >= 3)
}

#[cfg(not(windows))]
fn console_size() -> Option<(usize, usize)> {
    None
}

/// The height to fit to: only on a terminal (a pipe always gets everything), from the console
/// window or `LINES`; `None` when unknown, which means unlimited.
#[must_use]
pub fn height_for(lines: Option<&str>, is_terminal: bool, console: Option<usize>) -> Option<usize> {
    if !is_terminal {
        return None;
    }
    console.or_else(|| {
        lines
            .and_then(|l| l.trim().parse::<usize>().ok())
            .filter(|&h| h >= 3)
    })
}

/// The height of this process's terminal, if it is one and says how tall it is.
#[must_use]
pub fn detect_height() -> Option<usize> {
    let is_terminal = std::io::stdout().is_terminal();
    height_for(
        std::env::var("LINES").ok().as_deref(),
        is_terminal,
        if is_terminal {
            console_size().map(|(_, h)| h)
        } else {
            None
        },
    )
}

/// Terminal columns a character takes.
#[must_use]
pub fn char_width(c: char) -> usize {
    let u = u32::from(c);
    match u {
        0x0300..=0x036F | 0x200B..=0x200F | 0x20D0..=0x20FF | 0xFE00..=0xFE0F => 0,
        0x1100..=0x115F
        | 0x2E80..=0x303E
        | 0x3041..=0x33FF
        | 0x3400..=0x4DBF
        | 0x4E00..=0xA4CF
        | 0xAC00..=0xD7A3
        | 0xF900..=0xFAFF
        | 0xFE30..=0xFE6F
        | 0xFF00..=0xFF60
        | 0xFFE0..=0xFFE6
        | 0x1F300..=0x1F64F
        | 0x1F900..=0x1F9FF
        | 0x20000..=0x3FFFD => 2,
        _ => 1,
    }
}

/// Terminal columns a string takes.
#[must_use]
pub fn display_width(s: &str) -> usize {
    s.chars().map(char_width).sum()
}

#[derive(Debug, Clone)]
struct Column {
    header: String,
    align: Align,
    overflow: Overflow,
}

/// One table: optional title, header, rows.
#[derive(Debug, Clone)]
pub struct Table {
    title: Option<String>,
    cols: Vec<Column>,
    rows: Vec<Vec<String>>,
    empty: String,
}

impl Table {
    /// A table with these column headers (left aligned, wrapping).
    #[must_use]
    pub fn new(headers: &[&str]) -> Self {
        Table {
            title: None,
            cols: headers
                .iter()
                .map(|h| Column {
                    header: (*h).to_string(),
                    align: Align::Left,
                    overflow: Overflow::Wrap,
                })
                .collect(),
            rows: Vec::new(),
            empty: "(none)".to_string(),
        }
    }

    /// A two-column FIELD / VALUE table.
    #[must_use]
    pub fn fields(title: impl Into<String>) -> Self {
        Table::new(&["FIELD", "VALUE"]).title(title)
    }

    /// A one-column table with one row per line of `text`.
    #[must_use]
    pub fn lines(title: impl Into<String>, header: &str, text: &str) -> Self {
        let mut t = Table::new(&[header]).title(title);
        for l in text.lines() {
            t.push([l]);
        }
        t
    }

    #[must_use]
    pub fn title(mut self, title: impl Into<String>) -> Self {
        self.title = Some(title.into());
        self
    }

    /// Right-align column `col` (numbers).
    #[must_use]
    pub fn right(mut self, col: usize) -> Self {
        if let Some(c) = self.cols.get_mut(col) {
            c.align = Align::Right;
        }
        self
    }

    /// Truncate (with an ellipsis) instead of wrapping column `col`.
    #[must_use]
    pub fn truncate(mut self, col: usize) -> Self {
        if let Some(c) = self.cols.get_mut(col) {
            c.overflow = Overflow::Truncate;
        }
        self
    }

    /// What the first cell says when the table has no rows.
    #[must_use]
    pub fn when_empty(mut self, text: impl Into<String>) -> Self {
        self.empty = text.into();
        self
    }

    /// Append a row. Missing cells are empty, extra cells are dropped.
    pub fn push<I, S>(&mut self, cells: I)
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        let mut row: Vec<String> = cells
            .into_iter()
            .map(Into::into)
            .take(self.cols.len())
            .collect();
        row.resize(self.cols.len(), String::new());
        self.rows.push(row);
    }

    /// The number of body rows.
    #[must_use]
    pub fn row_count(&self) -> usize {
        self.rows.len()
    }

    /// The title, when there is one.
    #[must_use]
    pub fn title_text(&self) -> Option<&str> {
        self.title.as_deref()
    }

    /// A copy keeping only the last `keep` rows; the rows before them become one row
    /// `… N more rows (add: all)`. Title and header stay.
    #[must_use]
    pub fn elided(&self, keep: usize) -> Table {
        let total = self.rows.len();
        if total <= keep {
            return self.clone();
        }
        let mut t = self.clone();
        let cut = total - keep;
        t.rows.drain(..cut);
        let mut note = vec![String::new(); self.cols.len()];
        note[0] = format!(
            "… {cut} more row{} (add: all)",
            if cut == 1 { "" } else { "s" }
        );
        t.rows.insert(0, note);
        t
    }

    #[cfg(test)]
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    /// Draw the table. `max_width` is the terminal width to fit, or `None` to leave it alone.
    #[must_use]
    pub fn render(&self, style: Style, max_width: Option<usize>) -> String {
        if style == Style::Ascii && self.needs_fold() {
            return self.folded().render(style, max_width);
        }
        let g = style.glyphs();
        let n = self.cols.len();
        if n == 0 {
            return String::new();
        }
        let empty_row;
        let body: &[Vec<String>] = if self.rows.is_empty() {
            let mut r = vec![String::new(); n];
            r[0].clone_from(&self.empty);
            empty_row = [r];
            &empty_row
        } else {
            &self.rows
        };

        let mut widths: Vec<usize> = self.cols.iter().map(|c| text_width(&c.header)).collect();
        for r in body {
            for (w, c) in widths.iter_mut().zip(r) {
                *w = (*w).max(text_width(c));
            }
        }
        // The title spans the table; a long one widens the last column rather than being cut.
        let overhead = 3 * n + 1;
        let title_w = self.title.as_deref().map_or(0, text_width);
        let inner = |w: &[usize]| w.iter().sum::<usize>() + overhead;
        if title_w + 4 > inner(&widths) {
            widths[n - 1] += title_w + 4 - inner(&widths);
        }
        if let Some(max) = max_width {
            // Squeeze the widest columns first. A column keeps its header and its longest word
            // intact as long as possible, so words wrap instead of breaking in the middle.
            let longest_word = |i: usize| {
                body.iter()
                    .filter_map(|r| r.get(i))
                    .flat_map(|c| c.split_whitespace())
                    .map(display_width)
                    .max()
                    .unwrap_or(0)
            };
            let heads: Vec<usize> = (0..n)
                .map(|i| text_width(&self.cols[i].header).max(longest_word(i)).max(4))
                .collect();
            let words: Vec<usize> = (0..n).map(|i| longest_word(i).max(4)).collect();
            for floors in [heads, words, vec![4; n]] {
                while inner(&widths) > max {
                    let Some((i, _)) = widths
                        .iter()
                        .enumerate()
                        .filter(|(i, w)| **w > floors[*i])
                        .max_by_key(|(_, w)| **w)
                    else {
                        break;
                    };
                    widths[i] -= 1;
                }
            }
            if max < STACK_BELOW || inner(&widths) > max {
                return self.stacked(&g, body, max);
            }
        }
        let total = inner(&widths) - 2;
        debug_assert!(total >= 4);

        let mut out = Vec::new();
        let rule = |l: char, mid: char, r: char| {
            let mut s = String::new();
            s.push(l);
            for (i, w) in widths.iter().enumerate() {
                if i > 0 {
                    s.push(mid);
                }
                s.extend(std::iter::repeat_n(g.h, w + 2));
            }
            s.push(r);
            s
        };
        if let Some(t) = &self.title {
            let mut s = String::new();
            s.push(g.tl);
            s.extend(std::iter::repeat_n(g.h, total));
            s.push(g.tr);
            out.push(s);
            let shown = fit(
                &t.replace('\n', " "),
                total - 2,
                Overflow::Truncate,
                g.ellipsis,
            )
            .into_iter()
            .next()
            .unwrap_or_default();
            out.push(format!(
                "{} {}{} {}",
                g.v,
                shown,
                " ".repeat(total - 2 - display_width(&shown)),
                g.v
            ));
            out.push(rule(g.left, g.top, g.right));
        } else {
            out.push(rule(g.tl, g.top, g.tr));
        }
        let headers: Vec<Vec<String>> = self
            .cols
            .iter()
            .zip(&widths)
            .map(|(c, &w)| fit(&c.header, w, Overflow::Truncate, g.ellipsis))
            .collect();
        push_row(&mut out, &self.cols, &widths, &headers, g.v);
        out.push(rule(g.left, g.cross, g.right));
        for r in body {
            let cells: Vec<Vec<String>> = r
                .iter()
                .zip(self.cols.iter().zip(&widths))
                .map(|(text, (c, &w))| fit(text, w, c.overflow, g.ellipsis))
                .collect();
            push_row(&mut out, &self.cols, &widths, &cells, g.v);
        }
        out.push(rule(g.bl, g.bottom, g.br));
        out.join("\n")
    }
}

/// Marks that have a plain ASCII spelling, so a pipe never receives them.
pub const YES: &str = "\u{2713}";
pub const NO: &str = "\u{2013}";

fn fold_ascii(s: &str) -> String {
    s.replace(YES, "yes").replace(NO, "-").replace('…', "...")
}

impl Table {
    fn needs_fold(&self) -> bool {
        let has = |s: &str| s.contains(YES) || s.contains(NO) || s.contains('…');
        self.title.as_deref().is_some_and(has)
            || self.empty.contains(NO)
            || self.cols.iter().any(|c| has(&c.header))
            || self.rows.iter().flatten().any(|c| has(c))
    }

    fn folded(&self) -> Table {
        let mut t = self.clone();
        t.title = t.title.as_deref().map(fold_ascii);
        t.empty = fold_ascii(&t.empty);
        for c in &mut t.cols {
            c.header = fold_ascii(&c.header);
        }
        for cell in t.rows.iter_mut().flatten() {
            *cell = fold_ascii(cell);
        }
        t
    }
}

/// Terminals narrower than this get one `HEADER: value` block per row instead of a grid.
const STACK_BELOW: usize = 40;

impl Table {
    /// The narrow-terminal form: the title, then each row as `HEADER: value` lines.
    fn stacked(&self, g: &Glyphs, body: &[Vec<String>], max: usize) -> String {
        let max = max.max(8);
        let mut out = Vec::new();
        if let Some(t) = &self.title {
            let shown = fit(&t.replace('\n', " "), max, Overflow::Truncate, g.ellipsis)
                .into_iter()
                .next()
                .unwrap_or_default();
            out.push(g.h.to_string().repeat(display_width(&shown).max(1)));
            out.push(shown);
            out.push(g.h.to_string().repeat(max.min(24)));
        }
        let label_w = self
            .cols
            .iter()
            .map(|c| display_width(&c.header))
            .max()
            .unwrap_or(0)
            .min(max / 2);
        for (ri, row) in body.iter().enumerate() {
            if ri > 0 {
                out.push(String::new());
            }
            for (c, cell) in self.cols.iter().zip(row) {
                let label = fit(&c.header, label_w, Overflow::Truncate, g.ellipsis)
                    .into_iter()
                    .next()
                    .unwrap_or_default();
                let prefix = format!("{label}: ");
                let room = max.saturating_sub(display_width(&prefix)).max(1);
                for (li, line) in fit(cell, room, Overflow::Wrap, g.ellipsis)
                    .iter()
                    .enumerate()
                {
                    let lead = if li == 0 {
                        prefix.clone()
                    } else {
                        " ".repeat(display_width(&prefix))
                    };
                    out.push(format!("{lead}{line}").trim_end().to_string());
                }
            }
        }
        out.join("\n")
    }
}

/// The widest line of a cell.
fn text_width(s: &str) -> usize {
    s.lines().map(display_width).max().unwrap_or(0)
}

/// Print one table row: as many text lines as its tallest cell.
fn push_row(
    out: &mut Vec<String>,
    cols: &[Column],
    widths: &[usize],
    cells: &[Vec<String>],
    v: char,
) {
    let height = cells.iter().map(Vec::len).max().unwrap_or(1).max(1);
    for line in 0..height {
        let mut s = String::new();
        s.push(v);
        for ((c, &w), cell) in cols.iter().zip(widths).zip(cells) {
            let text = cell.get(line).map_or("", String::as_str);
            let pad = w.saturating_sub(display_width(text));
            s.push(' ');
            match c.align {
                Align::Left => {
                    s.push_str(text);
                    s.extend(std::iter::repeat_n(' ', pad));
                }
                Align::Right => {
                    s.extend(std::iter::repeat_n(' ', pad));
                    s.push_str(text);
                }
            }
            s.push(' ');
            s.push(v);
        }
        out.push(s);
    }
}

/// A cell's lines at width `w`.
fn fit(text: &str, w: usize, overflow: Overflow, ellipsis: &str) -> Vec<String> {
    let mut lines = Vec::new();
    for raw in text.replace('\t', " ").replace('\r', "").split('\n') {
        match overflow {
            Overflow::Wrap => lines.extend(wrap(raw, w)),
            Overflow::Truncate => lines.push(truncate(raw, w, ellipsis)),
        }
    }
    lines
}

fn truncate(s: &str, w: usize, ellipsis: &str) -> String {
    if display_width(s) <= w {
        return s.to_string();
    }
    let room = w.saturating_sub(display_width(ellipsis));
    let mut out = String::new();
    let mut used = 0;
    for c in s.chars() {
        let cw = char_width(c);
        if used + cw > room {
            break;
        }
        used += cw;
        out.push(c);
    }
    out.push_str(ellipsis);
    out
}

/// Break one line at spaces (or mid-word when a word is longer than `w`).
fn wrap(s: &str, w: usize) -> Vec<String> {
    let chars: Vec<char> = s.chars().collect();
    let w = w.max(1);
    let mut out = Vec::new();
    let mut start = 0;
    while start < chars.len() {
        let mut end = start;
        let mut used = 0;
        let mut last_space = None;
        while end < chars.len() {
            let cw = char_width(chars[end]);
            if used + cw > w {
                break;
            }
            if chars[end] == ' ' {
                last_space = Some(end);
            }
            used += cw;
            end += 1;
        }
        if end == chars.len() {
            out.push(chars[start..end].iter().collect());
            return out;
        }
        let (cut, next) = match last_space {
            Some(sp) if sp > start => (sp, sp + 1),
            _ => {
                let e = end.max(start + 1);
                (e, e)
            }
        };
        out.push(
            chars[start..cut]
                .iter()
                .collect::<String>()
                .trim_end()
                .to_string(),
        );
        start = next;
    }
    if out.is_empty() {
        out.push(String::new());
    }
    out
}

/// Several tables in sequence, one blank line between.
#[must_use]
pub fn render_all(tables: &[Table], style: Style, max_width: Option<usize>) -> String {
    tables
        .iter()
        .map(|t| t.render(style, max_width))
        .collect::<Vec<_>>()
        .join("\n\n")
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    fn sample() -> Table {
        let mut t = Table::new(&["NAME", "PID", "HZ"]).right(2);
        t.push(["Naga", "00a8", "1000"]);
        t.push(["Basilisk V3", "0099", "8000"]);
        t
    }

    #[test]
    fn ascii_table_has_header_rule_and_alignment() {
        let s = sample().render(Style::Ascii, None);
        assert_eq!(
            s,
            "\
+-------------+------+------+
| NAME        | PID  |   HZ |
+-------------+------+------+
| Naga        | 00a8 | 1000 |
| Basilisk V3 | 0099 | 8000 |
+-------------+------+------+"
        );
    }

    #[test]
    fn right_alignment_pads_on_the_left() {
        let mut t = Table::new(&["N"]).right(0);
        t.push(["5"]);
        t.push(["500"]);
        let s = t.render(Style::Ascii, None);
        assert!(s.contains("|   5 |") && s.contains("| 500 |"), "{s}");
    }

    #[test]
    fn unicode_table_is_rounded() {
        let s = sample().title("devices").render(Style::Unicode, None);
        let bar = |n: usize| "─".repeat(n);
        let expected = [
            format!("╭{}╮", bar(27)),
            format!("│ devices{} │", " ".repeat(18)),
            format!("├{}┬{}┬{}┤", bar(13), bar(6), bar(6)),
            "│ NAME        │ PID  │   HZ │".to_string(),
            format!("├{}┼{}┼{}┤", bar(13), bar(6), bar(6)),
            "│ Naga        │ 00a8 │ 1000 │".to_string(),
            "│ Basilisk V3 │ 0099 │ 8000 │".to_string(),
            format!("╰{}┴{}┴{}╯", bar(13), bar(6), bar(6)),
        ]
        .join(
            "
",
        );
        assert_eq!(s, expected);
    }

    #[test]
    fn every_line_is_the_same_width() {
        for style in [Style::Ascii, Style::Unicode] {
            let s = sample().title("devices and more").render(style, None);
            let widths: Vec<usize> = s.lines().map(display_width).collect();
            assert!(widths.windows(2).all(|w| w[0] == w[1]), "{s}");
        }
    }

    #[test]
    fn title_wider_than_the_table_widens_it() {
        let mut t = Table::new(&["A"]).title("a rather long title for a tiny table");
        t.push(["x"]);
        let s = t.render(Style::Ascii, None);
        assert!(
            s.contains("| a rather long title for a tiny table |"),
            "{s}"
        );
        let widths: Vec<usize> = s.lines().map(display_width).collect();
        assert!(widths.windows(2).all(|w| w[0] == w[1]), "{s}");
    }

    #[test]
    fn empty_table_shows_its_note() {
        let t = Table::new(&["NAME", "PID"])
            .title("devices")
            .when_empty("no devices");
        let s = t.render(Style::Ascii, None);
        assert!(s.contains("| no devices |"), "{s}");
        assert!(s.contains("| NAME       | PID |"), "{s}");
        assert!(t.is_empty());
    }

    #[test]
    fn long_cells_wrap_to_the_terminal_width() {
        let mut t = Table::new(&["K", "V"]);
        t.push([
            "path",
            "alpha beta gamma delta epsilon zeta eta theta iota kappa lambda",
        ]);
        let s = t.render(Style::Ascii, Some(40));
        assert!(s.lines().all(|l| display_width(l) <= 40), "{s}");
        for word in ["alpha", "epsilon", "theta"] {
            assert!(s.contains(word), "{word} lost: {s}");
        }
        assert!(s.lines().count() > 6, "wrapped onto more lines: {s}");
    }

    #[test]
    fn truncating_columns_end_in_an_ellipsis() {
        let mut t = Table::new(&["V"]).truncate(0);
        t.push(["abcdefghij".repeat(6)]);
        let ascii = t.render(Style::Ascii, Some(40));
        assert!(
            ascii.contains(&format!("| {}abc... |", "abcdefghij".repeat(3))),
            "{ascii}"
        );
        let uni = t.render(Style::Unicode, Some(40));
        assert!(
            uni.contains(&format!("│ {}abcde… │", "abcdefghij".repeat(3))),
            "{uni}"
        );
        assert!(ascii.lines().all(|l| display_width(l) <= 40));
    }

    #[test]
    fn a_word_longer_than_the_column_breaks_mid_word() {
        let mut t = Table::new(&["V"]);
        t.push(["0123456789".repeat(5)]);
        let s = t.render(Style::Ascii, Some(40));
        assert!(s.lines().all(|l| display_width(l) <= 40), "{s}");
        let first = format!("{}012345", "0123456789".repeat(3));
        let rest = format!("6789{}", "0123456789");
        assert!(s.contains(&format!("| {first} |")), "{s}");
        assert!(
            s.contains(&format!("| {rest}{} |", " ".repeat(36 - rest.len()))),
            "{s}"
        );
    }

    #[test]
    fn multi_line_cells_make_taller_rows() {
        let mut t = Table::new(&["A", "B"]);
        t.push(["one\ntwo", "x"]);
        let s = t.render(Style::Ascii, None);
        assert!(s.contains("| one | x |\n| two |   |"), "{s}");
    }

    #[test]
    fn wide_characters_count_two_columns() {
        assert_eq!(display_width("ab"), 2);
        assert_eq!(display_width("日本"), 4);
        assert_eq!(display_width("e\u{301}"), 1);
        let mut t = Table::new(&["V"]);
        t.push(["日本"]);
        t.push(["abcd"]);
        let s = t.render(Style::Ascii, None);
        let widths: Vec<usize> = s.lines().map(display_width).collect();
        assert!(widths.windows(2).all(|w| w[0] == w[1]), "{s}");
    }

    #[test]
    fn short_and_long_rows_are_normalised() {
        let mut t = Table::new(&["A", "B"]);
        t.push(["only"]);
        t.push(["1", "2", "3"]);
        let s = t.render(Style::Ascii, None);
        assert!(s.contains("| only |   |"), "{s}");
        assert!(!s.contains('3'), "{s}");
    }

    #[test]
    fn check_marks_fold_to_words_in_ascii() {
        let mut t = Table::new(&["CAP", "READ"]);
        t.push(["dpi", YES]);
        t.push(["battery set", NO]);
        let a = t.render(Style::Ascii, None);
        assert!(a.is_ascii(), "{a}");
        assert!(
            a.contains("| dpi         | yes  |") && a.contains("| battery set | -    |"),
            "{a}"
        );
        let u = t.render(Style::Unicode, None);
        assert!(u.contains("\u{2713}") && u.contains("\u{2013}"), "{u}");
    }

    #[test]
    fn sections_are_separated_by_a_blank_line() {
        let a = Table::new(&["A"]).title("one");
        let b = Table::new(&["B"]).title("two");
        let s = render_all(&[a, b], Style::Ascii, None);
        assert_eq!(s.lines().filter(|l| l.is_empty()).count(), 1, "{s}");
        assert!(s.contains("| one") && s.contains("| two"));
        assert_eq!(render_all(&[], Style::Ascii, None), "");
    }

    #[test]
    fn lines_helper_and_fields_helper() {
        let t = Table::lines("toml", "LINE", "a = 1\nb = 2");
        let s = t.render(Style::Ascii, None);
        assert!(s.contains("| a = 1 |") && s.contains("| b = 2 |"), "{s}");
        let f = Table::fields("x");
        assert_eq!(f.title_text(), Some("x"));
        assert!(f.render(Style::Ascii, None).contains("| FIELD  | VALUE |"));
    }

    #[test]
    fn style_follows_terminal_and_environment() {
        assert_eq!(style_for(true, None, Some("xterm"), None), Style::Unicode);
        assert_eq!(style_for(false, None, Some("xterm"), None), Style::Ascii);
        assert_eq!(style_for(true, Some("1"), None, None), Style::Ascii);
        assert_eq!(style_for(true, Some(""), None, None), Style::Unicode);
        assert_eq!(style_for(true, None, Some("dumb"), None), Style::Ascii);
        assert_eq!(
            style_for(false, None, None, Some("unicode")),
            Style::Unicode
        );
        assert_eq!(style_for(true, None, None, Some("ASCII")), Style::Ascii);
    }

    #[test]
    fn width_comes_from_a_sane_columns_value() {
        assert_eq!(width_from(Some("120")), Some(120));
        assert_eq!(width_from(Some(" 80 ")), Some(80));
        assert_eq!(width_from(Some("5")), None);
        assert_eq!(width_from(Some("wide")), None);
        assert_eq!(width_from(None), None);
    }

    fn modifiers() -> Table {
        let mut t = Table::new(&["WORD", "MEANING", "WHERE"]).title("modifier words");
        t.push([
            "safe",
            "read-only: every device write is refused before anything is sent",
            "any command",
        ]);
        t.push([
            "volatile",
            "session only: do not write onboard memory, keep it in the session",
            "dpi set, dpi stages set, brightness set, light static",
        ]);
        t.push([
            "persist",
            "store onboard (buttons: the active onboard slot)",
            "bind set, profile apply",
        ]);
        t
    }

    fn tokens(text: &str) -> Vec<String> {
        let mut v: Vec<String> = text
            .lines()
            .filter(|l| l.starts_with('|') || l.starts_with('│'))
            .flat_map(|l| l.split_whitespace())
            .filter(|w| *w != "|" && *w != "│")
            .map(String::from)
            .collect();
        v.sort();
        v
    }

    fn source_tokens(t: &Table) -> Vec<String> {
        let mut v: Vec<String> = Vec::new();
        v.extend(
            t.title
                .iter()
                .flat_map(|s| s.split_whitespace())
                .map(String::from),
        );
        v.extend(
            t.cols
                .iter()
                .flat_map(|c| c.header.split_whitespace())
                .map(String::from),
        );
        v.extend(
            t.rows
                .iter()
                .flatten()
                .flat_map(|c| c.split_whitespace())
                .map(String::from),
        );
        v.sort();
        v
    }

    #[test]
    fn nothing_overflows_at_any_width_and_wrapped_text_reassembles() {
        let t = modifiers();
        for style in [Style::Ascii, Style::Unicode] {
            for width in [40, 60, 80, 120] {
                let s = t.render(style, Some(width));
                let widths: Vec<usize> = s.lines().map(display_width).collect();
                assert!(widths.iter().all(|w| *w <= width), "{width}: {s}");
                assert!(widths.windows(2).all(|w| w[0] == w[1]), "{width}: {s}");
                assert_eq!(tokens(&s), source_tokens(&t), "{width}: {s}");
            }
        }
        // a wide terminal leaves the table at its natural width
        let natural = t.render(Style::Ascii, None);
        assert_eq!(t.render(Style::Ascii, Some(400)), natural);
    }

    #[test]
    fn wrapped_rows_keep_their_borders_aligned() {
        let s = modifiers().render(Style::Unicode, Some(50));
        for l in s.lines() {
            assert!(
                l.starts_with(['╭', '│', '├', '╰']) && l.ends_with(['╮', '│', '┤', '╯']),
                "{l}"
            );
        }
        assert!(s.lines().count() > 10, "long cells took more lines: {s}");
    }

    #[test]
    fn a_long_title_is_cut_to_the_width_never_overflowed() {
        let mut t = Table::new(&["A"])
            .title("a title that is far longer than any narrow terminal could show");
        t.push(["x"]);
        for style in [Style::Ascii, Style::Unicode] {
            let s = t.render(style, Some(40));
            assert!(s.lines().all(|l| display_width(l) <= 40), "{s}");
            assert!(s.contains('…') || s.contains("..."), "{s}");
        }
    }

    #[test]
    fn very_narrow_terminals_get_stacked_blocks() {
        let t = modifiers();
        for width in [20, 30, 39] {
            let s = t.render(Style::Ascii, Some(width));
            assert!(s.lines().all(|l| display_width(l) <= width), "{width}: {s}");
            assert!(!s.contains('+') || !s.contains('|'), "no grid: {s}");
            assert!(
                s.contains("WORD: safe") && s.contains("MEANING: read-only:"),
                "{s}"
            );
            // every source word survives (headers repeat per row, so compare as a set)
            for w in source_tokens(&t) {
                assert!(s.contains(&w), "{w} lost at {width}: {s}");
            }
        }
        let empty = Table::new(&["A", "B"]).title("t").when_empty("none here");
        assert!(
            empty
                .render(Style::Ascii, Some(30))
                .contains("A: none here")
        );
    }

    #[test]
    fn wide_characters_and_ticks_stay_aligned_when_squeezed() {
        let mut t = Table::new(&["CAP", "READ", "NOTE"]);
        t.push(["日本語 設定", YES, "漢字 かな カナ for the east asian text"]);
        t.push(["plain", NO, "plain ascii words that need wrapping here"]);
        for width in [40, 60] {
            let s = t.render(Style::Unicode, Some(width));
            let widths: Vec<usize> = s.lines().map(display_width).collect();
            assert!(widths.iter().all(|w| *w <= width), "{s}");
            assert!(widths.windows(2).all(|w| w[0] == w[1]), "{s}");
        }
    }

    #[test]
    fn width_for_defaults_to_100_on_a_terminal_and_nothing_when_piped() {
        assert_eq!(width_for(Some("72"), true, Some(150)), Some(72));
        assert_eq!(width_for(None, true, Some(150)), Some(150));
        assert_eq!(width_for(None, true, None), Some(100));
        assert_eq!(width_for(None, false, None), None);
        assert_eq!(width_for(Some("bogus"), true, None), Some(100));
        assert_eq!(width_for(Some("90"), false, None), Some(90));
    }
}
