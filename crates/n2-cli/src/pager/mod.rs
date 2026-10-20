//! The interactive pager for output taller than the terminal.
//!
//! Tall output used to be cut to fit the screen, which made long tables impossible to read in
//! full. Now, when stdout and stdin are both terminals and the rendered output has more lines than
//! the terminal has rows, it opens in a scrolling viewer on the alternate screen (like `less -X`:
//! leaving it restores what the terminal showed before and prints nothing). Everything else, a
//! pipe, a redirect, output that fits, or the `all` modifier word, prints inline as it always did.
//!
//! The code is split so that only a thin layer touches a terminal:
//!
//! * [`Scroll`] is the viewport state machine (key to new offset, clamping, status text). Pure.
//! * [`parse_input`] and [`char_key`] turn raw input into [`Key`]s. Pure.
//! * [`should_page`] is the decision. Pure.
//! * [`Terminal`] is the small trait the loop in [`run`] drives; `windows.rs` and `unix.rs` are
//!   the real implementations, and the tests use a fake one that feeds keys and records frames.

use std::fmt::Write as _;
use std::io::{self, IsTerminal as _};
use std::time::Duration;

#[cfg(unix)]
mod unix;
#[cfg(unix)]
use unix as platform;
#[cfg(windows)]
mod windows;
#[cfg(windows)]
use windows as platform;

/// A key press the pager understands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Key {
    LineDown,
    LineUp,
    HalfDown,
    HalfUp,
    PageDown,
    PageUp,
    Top,
    Bottom,
    Quit,
    /// A key with no meaning here; ignored.
    Other,
}

/// A plain character (or control character) typed at the terminal.
#[must_use]
pub fn char_key(c: char) -> Key {
    match c {
        'j' | '\r' | '\n' => Key::LineDown,
        'k' => Key::LineUp,
        '\u{4}' => Key::HalfDown,
        '\u{15}' => Key::HalfUp,
        ' ' | '\u{6}' => Key::PageDown,
        'b' | '\u{2}' => Key::PageUp,
        'g' => Key::Top,
        'G' => Key::Bottom,
        'q' | '\u{3}' | '\u{1b}' => Key::Quit,
        _ => Key::Other,
    }
}

/// Decode a chunk of terminal input bytes (VT sequences included) into keys. An escape that
/// ends the chunk is a bare Esc key; one that starts a sequence is an arrow, Home, End or page
/// key. A sequence split across two reads is not rejoined; it decodes as stray keys, which is
/// harmless at human typing speed.
#[must_use]
#[cfg_attr(windows, allow(dead_code))]
pub fn parse_input(bytes: &[u8]) -> Vec<Key> {
    let mut keys = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        i += 1;
        if b != 0x1b {
            keys.push(if b.is_ascii() {
                char_key(char::from(b))
            } else {
                Key::Other
            });
            continue;
        }
        match bytes.get(i) {
            None => keys.push(Key::Quit),
            Some(b'[' | b'O') => {
                i += 1;
                let start = i;
                while i < bytes.len() && !(0x40..=0x7e).contains(&bytes[i]) {
                    i += 1;
                }
                let Some(&fin) = bytes.get(i) else {
                    keys.push(Key::Other);
                    break;
                };
                let params = &bytes[start..i];
                i += 1;
                keys.push(match (fin, params) {
                    (b'A', _) => Key::LineUp,
                    (b'B', _) => Key::LineDown,
                    (b'H', _) | (b'~', b"1" | b"7") => Key::Top,
                    (b'F', _) | (b'~', b"4" | b"8") => Key::Bottom,
                    (b'~', b"5") => Key::PageUp,
                    (b'~', b"6") => Key::PageDown,
                    _ => Key::Other,
                });
            }
            Some(_) => {
                // Alt+key: ignore both bytes.
                i += 1;
                keys.push(Key::Other);
            }
        }
    }
    keys
}

/// What a key did to the viewport.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Flow {
    /// Nothing changed (at an end already, or an unmapped key).
    Stay,
    /// The offset moved; redraw.
    Moved,
    /// Leave the pager.
    Quit,
}

/// The viewport over `total` lines of content: `rows` content lines are visible from `top`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Scroll {
    total: usize,
    rows: usize,
    top: usize,
}

impl Scroll {
    /// A viewport at the top. `rows` is the content height (the terminal's minus the status bar);
    /// at least one.
    #[must_use]
    pub fn new(total: usize, rows: usize) -> Self {
        Scroll {
            total,
            rows: rows.max(1),
            top: 0,
        }
    }

    /// The first visible line (0-based).
    #[cfg(test)]
    #[must_use]
    pub fn top(&self) -> usize {
        self.top
    }

    /// The content height.
    #[must_use]
    pub fn rows(&self) -> usize {
        self.rows
    }

    fn max_top(&self) -> usize {
        self.total.saturating_sub(self.rows)
    }

    /// The visible range of lines.
    #[must_use]
    pub fn visible(&self) -> std::ops::Range<usize> {
        self.top..(self.top + self.rows).min(self.total)
    }

    /// The content or the terminal changed size: keep the offset where it can stay.
    pub fn resize(&mut self, total: usize, rows: usize) {
        self.total = total;
        self.rows = rows.max(1);
        self.top = self.top.min(self.max_top());
    }

    /// Apply one key.
    pub fn apply(&mut self, key: Key) -> Flow {
        let half = (self.rows / 2).max(1);
        // A page keeps one line of overlap, like `less`.
        let page = self.rows.saturating_sub(1).max(1);
        let target = match key {
            Key::LineDown => self.top.saturating_add(1),
            Key::LineUp => self.top.saturating_sub(1),
            Key::HalfDown => self.top.saturating_add(half),
            Key::HalfUp => self.top.saturating_sub(half),
            Key::PageDown => self.top.saturating_add(page),
            Key::PageUp => self.top.saturating_sub(page),
            Key::Top => 0,
            Key::Bottom => self.max_top(),
            Key::Quit => return Flow::Quit,
            Key::Other => return Flow::Stay,
        }
        .min(self.max_top());
        if target == self.top {
            Flow::Stay
        } else {
            self.top = target;
            Flow::Moved
        }
    }

    /// The status bar text.
    #[must_use]
    pub fn status(&self) -> String {
        let v = self.visible();
        let (first, last) = if v.is_empty() {
            (0, 0)
        } else {
            (v.start + 1, v.end)
        };
        format!(
            "lines {first}-{last} of {}  (q quit, j/k, ctrl+d/u, space/b, g/G)",
            self.total
        )
    }
}

/// Whether to open the pager: only with a terminal on both stdout and stdin, no `all`, a known
/// terminal height, and more lines than fit on it.
#[must_use]
pub fn should_page(
    stdout_tty: bool,
    stdin_tty: bool,
    all: bool,
    lines: usize,
    height: Option<usize>,
) -> bool {
    stdout_tty && stdin_tty && !all && height.is_some_and(|h| lines > h)
}

/// The text of `s` clipped to `cols` terminal columns.
fn clip(s: &str, cols: usize) -> String {
    let mut out = String::new();
    let mut used = 0;
    for c in s.chars() {
        let w = crate::table::char_width(c);
        if used + w > cols {
            break;
        }
        used += w;
        out.push(c);
    }
    out
}

/// One whole screen: the visible lines, each on its own row, then the status bar in reverse
/// video on the last row. Rows are addressed absolutely, so nothing scrolls.
fn frame(lines: &[String], scroll: &Scroll, cols: usize, term_rows: usize) -> String {
    let mut f = String::new();
    let visible = scroll.visible();
    for r in 0..scroll.rows() {
        let i = visible.start + r;
        let _ = write!(f, "\x1b[{};1H", r + 1);
        if i < visible.end
            && let Some(line) = lines.get(i)
        {
            f.push_str(&clip(line, cols));
        }
        f.push_str("\x1b[K");
    }
    let status = clip(&scroll.status(), cols);
    let pad = cols.saturating_sub(crate::table::display_width(&status));
    let _ = write!(
        f,
        "\x1b[{term_rows};1H\x1b[7m{status}{}\x1b[0m",
        " ".repeat(pad)
    );
    f
}

/// What the input side produced within one wait.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Event {
    Key(Key),
    /// Nothing happened within the timeout (the loop re-measures the terminal).
    Idle,
}

/// The terminal as the pager loop sees it.
pub trait Terminal {
    /// Columns and rows right now, when known.
    fn size(&mut self) -> Option<(usize, usize)>;
    /// Wait up to about `timeout` for the next key.
    fn next_event(&mut self, timeout: Duration) -> io::Result<Event>;
    /// Write output (escape sequences included) and flush.
    fn write(&mut self, s: &str) -> io::Result<()>;
}

const ENTER: &str = "\x1b[?1049h\x1b[?7l\x1b[?25l\x1b[2J";
const LEAVE: &str = "\x1b[?25h\x1b[?7h\x1b[?1049l";
const POLL: Duration = Duration::from_millis(100);

/// The alternate screen, entered on creation and left on drop, so every exit path (an error,
/// a panic that unwinds) gives the terminal back.
struct Screen<'a, T: Terminal> {
    term: &'a mut T,
}

impl<'a, T: Terminal> Screen<'a, T> {
    fn enter(term: &'a mut T) -> io::Result<Self> {
        term.write(ENTER)?;
        Ok(Screen { term })
    }
}

impl<T: Terminal> Drop for Screen<'_, T> {
    fn drop(&mut self) {
        let _ = self.term.write(LEAVE);
    }
}

/// Show `render(cols)` (one string per line, laid out for that many columns) in the pager until
/// the user quits. The terminal is re-measured on every pass; a new size re-renders the content
/// for the new width and re-clamps the viewport.
pub fn run<T: Terminal>(term: &mut T, render: &dyn Fn(usize) -> Vec<String>) -> io::Result<()> {
    let (mut cols, mut term_rows) = term.size().unwrap_or((80, 24));
    let screen = Screen::enter(term)?;
    let mut lines = render(cols);
    let mut scroll = Scroll::new(lines.len(), term_rows.saturating_sub(1));
    let mut dirty = true;
    loop {
        if dirty {
            let f = frame(&lines, &scroll, cols, term_rows);
            screen.term.write(&f)?;
            dirty = false;
        }
        let event = screen.term.next_event(POLL)?;
        if let Some((c, r)) = screen.term.size()
            && (c, r) != (cols, term_rows)
        {
            if c != cols {
                lines = render(c);
            }
            (cols, term_rows) = (c, r);
            scroll.resize(lines.len(), term_rows.saturating_sub(1));
            // The old frame may be wider or taller than the new screen.
            screen.term.write("\x1b[2J")?;
            dirty = true;
        }
        match event {
            Event::Key(k) => match scroll.apply(k) {
                Flow::Quit => break,
                Flow::Moved => dirty = true,
                Flow::Stay => {}
            },
            Event::Idle => {}
        }
    }
    Ok(())
}

/// The size of this process's terminal (columns, rows), when it is one and says.
#[must_use]
pub fn size() -> Option<(usize, usize)> {
    platform::size().filter(|&(w, h)| w >= 20 && h >= 3)
}

/// Page the output if it should be paged. `first` is the output rendered for the detected width
/// and `render` renders it for another width. Returns `true` when the pager ran and the user is
/// done, `false` when the caller should print inline (not a terminal, fits, `all`, or the
/// terminal could not be set up).
pub fn page_if_needed(all: bool, first: &str, render: &dyn Fn(usize) -> String) -> bool {
    let wanted = should_page(
        io::stdout().is_terminal(),
        io::stdin().is_terminal(),
        all,
        first.lines().count(),
        size().map(|(_, h)| h),
    );
    if !wanted {
        return false;
    }
    let Ok(mut term) = platform::Console::open() else {
        return false;
    };
    run(&mut term, &|cols| {
        render(cols).lines().map(str::to_string).collect()
    })
    .is_ok()
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use std::collections::VecDeque;

    fn scroll(total: usize, rows: usize) -> Scroll {
        Scroll::new(total, rows)
    }

    fn press(s: &mut Scroll, keys: &[Key]) {
        for &k in keys {
            s.apply(k);
        }
    }

    #[test]
    fn line_keys_move_one_line_and_clamp() {
        let mut s = scroll(100, 10);
        assert_eq!(s.apply(Key::LineUp), Flow::Stay, "already at the top");
        assert_eq!(s.apply(Key::LineDown), Flow::Moved);
        assert_eq!(s.top(), 1);
        assert_eq!(s.apply(Key::LineUp), Flow::Moved);
        assert_eq!(s.top(), 0);
        s.apply(Key::Bottom);
        assert_eq!(s.top(), 90);
        assert_eq!(s.apply(Key::LineDown), Flow::Stay, "already at the bottom");
        assert_eq!(s.top(), 90);
    }

    #[test]
    fn half_pages_are_half_the_viewport() {
        let mut s = scroll(100, 10);
        s.apply(Key::HalfDown);
        assert_eq!(s.top(), 5);
        s.apply(Key::HalfDown);
        assert_eq!(s.top(), 10);
        s.apply(Key::HalfUp);
        assert_eq!(s.top(), 5);
        press(&mut s, &[Key::HalfUp, Key::HalfUp]);
        assert_eq!(s.top(), 0, "clamped at the top");
        s.apply(Key::Bottom);
        assert_eq!(s.apply(Key::HalfDown), Flow::Stay);
        // an odd height rounds down; a one-row viewport still moves
        let mut odd = scroll(100, 7);
        odd.apply(Key::HalfDown);
        assert_eq!(odd.top(), 3);
        let mut one = scroll(10, 1);
        one.apply(Key::HalfDown);
        assert_eq!(one.top(), 1);
    }

    #[test]
    fn full_pages_overlap_by_one_line() {
        let mut s = scroll(100, 10);
        s.apply(Key::PageDown);
        assert_eq!(s.top(), 9);
        s.apply(Key::PageDown);
        assert_eq!(s.top(), 18);
        s.apply(Key::PageUp);
        assert_eq!(s.top(), 9);
        press(&mut s, &[Key::PageUp, Key::PageUp]);
        assert_eq!(s.top(), 0);
        for _ in 0..20 {
            s.apply(Key::PageDown);
        }
        assert_eq!(s.top(), 90, "clamped at the bottom");
        let mut one = scroll(10, 1);
        one.apply(Key::PageDown);
        assert_eq!(one.top(), 1, "a one-row page still moves");
    }

    #[test]
    fn top_and_bottom_jump() {
        let mut s = scroll(212, 37);
        assert_eq!(s.apply(Key::Top), Flow::Stay);
        assert_eq!(s.apply(Key::Bottom), Flow::Moved);
        assert_eq!(s.top(), 175);
        assert_eq!(s.visible(), 175..212);
        assert_eq!(s.apply(Key::Bottom), Flow::Stay);
        assert_eq!(s.apply(Key::Top), Flow::Moved);
        assert_eq!(s.top(), 0);
    }

    #[test]
    fn quit_and_other_keys() {
        let mut s = scroll(100, 10);
        assert_eq!(s.apply(Key::Quit), Flow::Quit);
        assert_eq!(s.apply(Key::Other), Flow::Stay);
        assert_eq!(s.top(), 0);
    }

    #[test]
    fn content_shorter_than_the_screen_never_scrolls() {
        let mut s = scroll(5, 10);
        for k in [
            Key::LineDown,
            Key::HalfDown,
            Key::PageDown,
            Key::Bottom,
            Key::LineUp,
            Key::PageUp,
            Key::Top,
        ] {
            assert_eq!(s.apply(k), Flow::Stay, "{k:?}");
            assert_eq!(s.top(), 0);
        }
        assert_eq!(s.visible(), 0..5);
        assert!(s.status().starts_with("lines 1-5 of 5  "));
    }

    #[test]
    fn empty_content_is_safe() {
        let mut s = scroll(0, 10);
        for k in [Key::LineDown, Key::PageDown, Key::Bottom, Key::HalfUp] {
            assert_eq!(s.apply(k), Flow::Stay);
        }
        assert!(s.visible().is_empty());
        assert!(s.status().starts_with("lines 0-0 of 0  "));
        assert_eq!(scroll(0, 0).rows(), 1, "rows never reach zero");
    }

    #[test]
    fn the_status_names_the_visible_range() {
        let mut s = scroll(212, 37);
        assert_eq!(
            s.status(),
            "lines 1-37 of 212  (q quit, j/k, ctrl+d/u, space/b, g/G)"
        );
        s.apply(Key::Bottom);
        assert!(
            s.status().starts_with("lines 176-212 of 212"),
            "{}",
            s.status()
        );
    }

    #[test]
    fn shrinking_keeps_the_offset_and_growing_clamps_it() {
        let mut s = scroll(100, 10);
        s.apply(Key::Bottom);
        assert_eq!(s.top(), 90);
        s.resize(100, 30);
        assert_eq!(s.top(), 70, "a taller screen pulls the offset back");
        s.resize(100, 5);
        assert_eq!(s.top(), 70, "a shorter screen keeps it");
        assert_eq!(s.visible(), 70..75);
        s.resize(40, 5);
        assert_eq!(s.top(), 35, "less content clamps it");
        s.resize(3, 5);
        assert_eq!(s.top(), 0);
        s.resize(0, 5);
        assert!(s.visible().is_empty());
    }

    #[test]
    fn chars_map_to_keys() {
        for (c, k) in [
            ('j', Key::LineDown),
            ('\r', Key::LineDown),
            ('k', Key::LineUp),
            ('\u{4}', Key::HalfDown),
            ('\u{15}', Key::HalfUp),
            (' ', Key::PageDown),
            ('\u{6}', Key::PageDown),
            ('b', Key::PageUp),
            ('\u{2}', Key::PageUp),
            ('g', Key::Top),
            ('G', Key::Bottom),
            ('q', Key::Quit),
            ('\u{3}', Key::Quit),
            ('\u{1b}', Key::Quit),
            ('x', Key::Other),
            ('f', Key::Other),
        ] {
            assert_eq!(char_key(c), k, "{c:?}");
        }
    }

    #[test]
    fn escape_sequences_decode() {
        assert_eq!(parse_input(b"\x1b[A"), [Key::LineUp]);
        assert_eq!(parse_input(b"\x1b[B"), [Key::LineDown]);
        assert_eq!(parse_input(b"\x1bOA\x1bOB"), [Key::LineUp, Key::LineDown]);
        assert_eq!(parse_input(b"\x1b[5~"), [Key::PageUp]);
        assert_eq!(parse_input(b"\x1b[6~"), [Key::PageDown]);
        assert_eq!(parse_input(b"\x1b[H"), [Key::Top]);
        assert_eq!(parse_input(b"\x1b[1~"), [Key::Top]);
        assert_eq!(parse_input(b"\x1b[7~"), [Key::Top]);
        assert_eq!(parse_input(b"\x1b[F"), [Key::Bottom]);
        assert_eq!(parse_input(b"\x1b[4~"), [Key::Bottom]);
        assert_eq!(parse_input(b"\x1b[8~"), [Key::Bottom]);
        assert_eq!(
            parse_input(b"\x1b[1;5C"),
            [Key::Other],
            "modified right arrow"
        );
        assert_eq!(parse_input(b"\x1b[3~"), [Key::Other], "delete");
    }

    #[test]
    fn a_lone_escape_quits_and_mixed_input_decodes_in_order() {
        assert_eq!(parse_input(b"\x1b"), [Key::Quit]);
        assert_eq!(
            parse_input(b"jj\x1b[Bq"),
            [Key::LineDown, Key::LineDown, Key::LineDown, Key::Quit]
        );
        assert_eq!(parse_input(b"\x1bx"), [Key::Other], "alt+x is ignored");
        assert_eq!(
            parse_input(b"\x1b["),
            [Key::Other],
            "a cut-off sequence is ignored"
        );
        assert_eq!(parse_input("\u{e9}".as_bytes()), [Key::Other, Key::Other]);
        assert!(parse_input(b"").is_empty());
    }

    #[test]
    fn the_decision_needs_two_terminals_a_tall_output_and_no_all() {
        // tty / non-tty
        assert!(should_page(true, true, false, 100, Some(40)));
        assert!(
            !should_page(false, true, false, 100, Some(40)),
            "stdout piped"
        );
        assert!(
            !should_page(true, false, false, 100, Some(40)),
            "stdin piped"
        );
        assert!(!should_page(false, false, false, 100, Some(40)));
        // fits / does not fit
        assert!(
            !should_page(true, true, false, 40, Some(40)),
            "exactly the height fits"
        );
        assert!(should_page(true, true, false, 41, Some(40)));
        assert!(!should_page(true, true, false, 0, Some(40)));
        // `all`
        assert!(!should_page(true, true, true, 1000, Some(40)));
        // unknown height: no pager
        assert!(!should_page(true, true, false, 1000, None));
    }

    #[test]
    fn clipping_counts_columns_not_chars() {
        assert_eq!(clip("abcdef", 4), "abcd");
        assert_eq!(clip("ab", 4), "ab");
        assert_eq!(
            clip("\u{65e5}\u{672c}\u{8a9e}", 5),
            "\u{65e5}\u{672c}",
            "a wide char does not straddle the edge"
        );
        assert_eq!(clip("abc", 0), "");
    }

    #[test]
    fn a_frame_addresses_every_row_and_ends_in_a_reverse_video_status() {
        let lines: Vec<String> = (0..10).map(|i| format!("row {i}")).collect();
        let mut s = scroll(10, 3);
        s.apply(Key::LineDown);
        let f = frame(&lines, &s, 70, 4);
        assert!(
            f.starts_with("\x1b[1;1Hrow 1\x1b[K\x1b[2;1Hrow 2\x1b[K\x1b[3;1Hrow 3\x1b[K"),
            "{f:?}"
        );
        assert!(f.contains("\x1b[4;1H\x1b[7mlines 2-4 of 10  "), "{f:?}");
        assert!(f.ends_with("\x1b[0m"));
        // the bar fills the width exactly
        let bar = f
            .rsplit("\x1b[7m")
            .next()
            .unwrap()
            .trim_end_matches("\x1b[0m");
        assert_eq!(crate::table::display_width(bar), 70);
        // long lines are clipped to the width
        let wide = vec!["x".repeat(200)];
        let f = frame(&wide, &scroll(1, 2), 30, 3);
        assert!(
            f.contains(&format!("\x1b[1;1H{}\x1b[K", "x".repeat(30))),
            "{f:?}"
        );
        // rows past the content are blank
        assert!(f.contains("\x1b[2;1H\x1b[K"), "{f:?}");
    }

    /// A terminal that replays scripted events and records what is written.
    struct Fake {
        events: VecDeque<io::Result<Event>>,
        sizes: VecDeque<(usize, usize)>,
        last_size: (usize, usize),
        out: Vec<String>,
    }

    impl Fake {
        fn new(size: (usize, usize), keys: &[Key]) -> Self {
            let mut events: VecDeque<io::Result<Event>> =
                keys.iter().map(|&k| Ok(Event::Key(k))).collect();
            events.push_back(Err(io::ErrorKind::UnexpectedEof.into()));
            Fake {
                events,
                sizes: VecDeque::new(),
                last_size: size,
                out: Vec::new(),
            }
        }
        fn all_output(&self) -> String {
            self.out.concat()
        }
    }

    impl Terminal for Fake {
        fn size(&mut self) -> Option<(usize, usize)> {
            if let Some(s) = self.sizes.pop_front() {
                self.last_size = s;
            }
            Some(self.last_size)
        }
        fn next_event(&mut self, _timeout: Duration) -> io::Result<Event> {
            self.events
                .pop_front()
                .unwrap_or_else(|| Err(io::ErrorKind::UnexpectedEof.into()))
        }
        fn write(&mut self, s: &str) -> io::Result<()> {
            self.out.push(s.to_string());
            Ok(())
        }
    }

    fn content(n: usize) -> impl Fn(usize) -> Vec<String> {
        move |_| (0..n).map(|i| format!("row {i}")).collect()
    }

    /// The "lines a-b of n" part of every frame that carries a status bar.
    fn statuses(t: &Fake) -> Vec<String> {
        t.out
            .iter()
            .filter_map(|f| {
                let rest = f.split("\x1b[7m").nth(1)?;
                Some(rest.split("  (q quit").next()?.to_string())
            })
            .collect()
    }

    #[test]
    fn the_loop_enters_draws_scrolls_and_leaves_on_quit() {
        let mut t = Fake::new(
            (40, 6),
            &[
                Key::LineDown,
                Key::Bottom,
                Key::Other,
                Key::Quit,
                Key::LineDown,
            ],
        );
        run(&mut t, &content(20)).unwrap();
        assert_eq!(t.out.first().unwrap(), ENTER);
        assert_eq!(t.out.last().unwrap(), LEAVE);
        assert_eq!(
            statuses(&t),
            ["lines 1-5 of 20", "lines 2-6 of 20", "lines 16-20 of 20"]
        );
        assert_eq!(
            t.events.len(),
            2,
            "stopped at quit, not at the end of the script"
        );
        assert!(t.all_output().contains("row 19"));
    }

    #[test]
    fn an_unmoved_key_does_not_redraw() {
        let mut t = Fake::new((40, 6), &[Key::LineUp, Key::Top, Key::Quit]);
        run(&mut t, &content(20)).unwrap();
        assert_eq!(statuses(&t), ["lines 1-5 of 20"], "only the first frame");
    }

    #[test]
    fn running_out_of_input_leaves_the_alternate_screen() {
        let mut t = Fake::new((40, 6), &[]);
        assert!(run(&mut t, &content(20)).is_err());
        assert_eq!(t.out.last().unwrap(), LEAVE);
    }

    #[test]
    fn a_resize_rerenders_for_the_new_width_and_reclamps() {
        let mut t = Fake::new((40, 6), &[Key::Bottom, Key::Other, Key::Quit]);
        // size() is read once before entering, then once per pass: the window grows on pass 2
        t.sizes = VecDeque::from([(40, 6), (40, 6), (60, 11)]);
        let widths = std::cell::RefCell::new(Vec::new());
        let render = |cols: usize| -> Vec<String> {
            widths.borrow_mut().push(cols);
            (0..20).map(|i| format!("row {i} @{cols}")).collect()
        };
        run(&mut t, &render).unwrap();
        assert_eq!(*widths.borrow(), [40, 60]);
        assert_eq!(
            statuses(&t),
            ["lines 1-5 of 20", "lines 16-20 of 20", "lines 11-20 of 20"],
            "after growing to ten rows the offset is re-clamped"
        );
        assert!(t.all_output().contains("row 19 @60"));
        assert!(
            t.out.iter().any(|f| f == "\x1b[2J"),
            "cleared after the resize"
        );
    }

    #[test]
    fn a_height_only_change_does_not_rerender() {
        let mut t = Fake::new((40, 6), &[Key::Other, Key::Quit]);
        t.sizes = VecDeque::from([(40, 6), (40, 9)]);
        let n = std::cell::Cell::new(0);
        let render = |_: usize| -> Vec<String> {
            n.set(n.get() + 1);
            vec!["a".into(); 30]
        };
        run(&mut t, &render).unwrap();
        assert_eq!(n.get(), 1);
        assert_eq!(statuses(&t), ["lines 1-5 of 30", "lines 1-8 of 30"]);
    }

    #[test]
    fn shrinking_the_window_shows_fewer_rows() {
        let mut t = Fake::new((40, 10), &[Key::Other, Key::Quit]);
        t.sizes = VecDeque::from([(40, 10), (30, 4)]);
        run(&mut t, &content(30)).unwrap();
        assert_eq!(statuses(&t), ["lines 1-9 of 30", "lines 1-3 of 30"]);
    }

    #[test]
    fn an_unknown_size_falls_back_to_80_by_24() {
        struct NoSize(Fake);
        impl Terminal for NoSize {
            fn size(&mut self) -> Option<(usize, usize)> {
                None
            }
            fn next_event(&mut self, t: Duration) -> io::Result<Event> {
                self.0.next_event(t)
            }
            fn write(&mut self, s: &str) -> io::Result<()> {
                self.0.write(s)
            }
        }
        let mut t = NoSize(Fake::new((1, 1), &[Key::Quit]));
        run(&mut t, &content(100)).unwrap();
        assert_eq!(statuses(&t.0), ["lines 1-23 of 100"]);
    }

    #[test]
    fn the_screen_is_restored_when_the_content_panics() {
        let mut t = Fake::new((40, 6), &[Key::Quit]);
        t.sizes = VecDeque::from([(40, 6), (50, 6)]);
        let boom = |cols: usize| -> Vec<String> {
            assert!(cols != 50, "render exploded");
            vec!["x".into(); 20]
        };
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| run(&mut t, &boom)));
        assert!(r.is_err());
        assert_eq!(t.out.first().unwrap(), ENTER);
        assert_eq!(t.out.last().unwrap(), LEAVE, "Drop gave the terminal back");
    }

    #[test]
    fn an_input_error_still_restores_the_screen() {
        let mut t = Fake::new((40, 6), &[]);
        t.events = VecDeque::from([Err(io::Error::other("lost the console"))]);
        assert!(run(&mut t, &content(20)).is_err());
        assert_eq!(t.out.last().unwrap(), LEAVE);
    }

    #[test]
    fn empty_content_still_runs_and_quits() {
        let mut t = Fake::new((40, 6), &[Key::LineDown, Key::Quit]);
        run(&mut t, &content(0)).unwrap();
        assert_eq!(statuses(&t), ["lines 0-0 of 0"]);
    }
}
