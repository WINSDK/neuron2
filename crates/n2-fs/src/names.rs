//! File-name rules shared by every store: which stems are unusable on some platform.

/// Names that are reserved device files on Windows and unusable as file stems there (compared
/// case-insensitively).
pub const RESERVED_DEVICE_NAMES: &[&str] = &[
    "con", "prn", "aux", "nul", "com1", "com2", "com3", "com4", "com5", "com6", "com7", "com8",
    "com9", "lpt1", "lpt2", "lpt3", "lpt4", "lpt5", "lpt6", "lpt7", "lpt8", "lpt9",
];

/// Is `stem` a reserved device name on Windows (`CON`, `nul`, `Com1`, ...)?
#[must_use]
pub fn is_reserved(stem: &str) -> bool {
    RESERVED_DEVICE_NAMES.contains(&stem.to_ascii_lowercase().as_str())
}

/// Is `name` a strict, portable file stem: 1..=`max_len` bytes of `[A-Za-z0-9_-]` (no separators,
/// dots or spaces) and not a reserved device name?
#[must_use]
pub fn is_strict_stem(name: &str, max_len: usize) -> bool {
    (1..=max_len).contains(&name.len())
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
        && !is_reserved(name)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn reserved_names_are_case_insensitive() {
        assert!(is_reserved("CON") && is_reserved("Com1") && is_reserved("nul"));
        assert!(!is_reserved("console") && !is_reserved("com10"));
    }

    #[test]
    fn strict_stems() {
        assert!(is_strict_stem("Night-2_x", 64));
        for bad in ["", "a b", "a.b", "a/b", "nul", "\u{e9}"] {
            assert!(!is_strict_stem(bad, 64), "{bad:?}");
        }
        assert!(!is_strict_stem("abc", 2));
    }
}
