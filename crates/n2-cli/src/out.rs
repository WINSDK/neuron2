//! Output contract shared by every command.
//!
//! A command returns an [`Out`]: the JSON document it would print under `--json` plus the human
//! text. Rendering is a pure function, so output is testable without capturing stdout. Reads emit
//! their data; writes emit the state read back from the device, so a script never has to guess
//! whether an edit landed. Errors go to stderr (`{"error": "...", "tip": "..."}` under `--json`).

use serde_json::Value;
use std::borrow::Cow;

/// One command's result.
#[derive(Debug)]
pub struct Out {
    /// The document printed under `--json`.
    pub json: Value,
    /// The human rendering (no trailing newline).
    pub text: String,
}

impl Out {
    pub fn new(json: Value, text: impl Into<String>) -> Self {
        Out {
            json,
            text: text.into(),
        }
    }

    /// The text to print on stdout.
    #[must_use]
    pub fn render(&self, json: bool) -> Cow<'_, str> {
        if json {
            Cow::Owned(
                serde_json::to_string_pretty(&self.json)
                    .unwrap_or_else(|e| format!("{{\"error\":\"could not render JSON: {e}\"}}")),
            )
        } else {
            Cow::Borrowed(&self.text)
        }
    }
}

/// Render an error for stderr: plain `error: ...` plus an optional `tip: ...` line, or one JSON
/// object under `--json`.
#[must_use]
pub fn error_text(message: &str, tip: Option<&str>, json: bool) -> String {
    if json {
        let mut v = serde_json::json!({ "error": message });
        if let Some(t) = tip {
            v["tip"] = Value::String(t.to_string());
        }
        v.to_string()
    } else {
        match tip {
            Some(t) => format!("error: {message}\ntip: {t}"),
            None => format!("error: {message}"),
        }
    }
}

/// A left-aligned text table; the last column is not padded, so lines carry no trailing spaces.
#[must_use]
pub fn table(headers: &[&str], rows: &[Vec<String>]) -> String {
    let cols = headers.len();
    let mut widths: Vec<usize> = headers.iter().map(|h| h.chars().count()).collect();
    for r in rows {
        for (i, c) in r.iter().take(cols).enumerate() {
            widths[i] = widths[i].max(c.chars().count());
        }
    }
    let line = |cells: &[&str]| {
        let mut s = String::new();
        for (i, c) in cells.iter().enumerate() {
            if i + 1 == cols {
                s.push_str(c);
            } else {
                s.push_str(c);
                s.push_str(&" ".repeat(widths[i] - c.chars().count() + 2));
            }
        }
        s.trim_end().to_string()
    };
    let mut lines = vec![line(headers)];
    for r in rows {
        lines.push(line(&r.iter().map(String::as_str).collect::<Vec<_>>()));
    }
    lines.join("\n")
}

/// Append `line` to `text` on a new line.
pub fn add_line(text: &mut String, line: &str) {
    text.push('\n');
    text.push_str(line);
}

/// `1234 -> "1234"`, hex pid as the CLI prints and accepts it: four lowercase digits.
#[must_use]
pub fn pid_hex(pid: u16) -> String {
    format!("{pid:04x}")
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn render_switches_on_the_flag() {
        let o = Out::new(json!({ "x": 1 }), "x is 1");
        assert_eq!(o.render(false), "x is 1");
        let j: Value = serde_json::from_str(&o.render(true)).unwrap();
        assert_eq!(j, json!({ "x": 1 }));
    }

    #[test]
    fn errors_carry_a_tip_line_or_field() {
        assert_eq!(error_text("boom", None, false), "error: boom");
        assert_eq!(
            error_text("boom", Some("try x"), false),
            "error: boom\ntip: try x"
        );
        let j: Value = serde_json::from_str(&error_text("boom", Some("try x"), true)).unwrap();
        assert_eq!(j, json!({ "error": "boom", "tip": "try x" }));
        let j: Value = serde_json::from_str(&error_text("boom", None, true)).unwrap();
        assert_eq!(j, json!({ "error": "boom" }));
    }

    #[test]
    fn table_aligns_and_does_not_pad_the_last_column() {
        let t = table(
            &["NAME", "PID"],
            &[
                vec!["Naga".into(), "00a8".into()],
                vec!["Basilisk V3".into(), "0099".into()],
            ],
        );
        assert_eq!(t, "NAME         PID\nNaga         00a8\nBasilisk V3  0099");
        assert!(t.lines().all(|l| l == l.trim_end()));
    }

    #[test]
    fn pid_is_four_hex_digits() {
        assert_eq!(pid_hex(0xa8), "00a8");
    }
}
