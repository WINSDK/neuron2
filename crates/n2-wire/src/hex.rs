//! The one hex codec for byte strings (records, payloads, diagnostics).

use std::fmt::Write as _;

/// `[0x02, 0x1e]` -> `"021e"`: lowercase, no separators (the stored / JSON form).
#[must_use]
pub fn to_hex(bytes: impl AsRef<[u8]>) -> String {
    bytes.as_ref().iter().fold(String::new(), |mut s, b| {
        let _ = write!(s, "{b:02x}");
        s
    })
}

/// `[0x02, 0x1e]` -> `"02 1E"`: uppercase, space separated (the form used in diagnostics).
#[must_use]
pub fn to_hex_spaced(bytes: impl AsRef<[u8]>) -> String {
    bytes
        .as_ref()
        .iter()
        .map(|b| format!("{b:02X}"))
        .collect::<Vec<_>>()
        .join(" ")
}

/// `"021e"` (either case, no separators) -> `[0x02, 0x1e]`; `None` for an odd length or a
/// non-hex character.
#[must_use]
pub fn from_hex(text: &str) -> Option<Vec<u8>> {
    let digits = text.as_bytes();
    if digits.len() % 2 != 0 {
        return None;
    }
    digits
        .chunks(2)
        .map(|pair| {
            let hi = char::from(pair[0]).to_digit(16)?;
            let lo = char::from(pair[1]).to_digit(16)?;
            Some((hi * 16 + lo) as u8)
        })
        .collect()
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_and_rejects_junk() {
        let b = [0x02, 0x01, 0x00, 0x1e, 0xff];
        assert_eq!(to_hex(b), "0201001eff");
        assert_eq!(to_hex_spaced(b), "02 01 00 1E FF");
        assert_eq!(from_hex("0201001eFF").unwrap(), b);
        assert_eq!(from_hex("").unwrap(), Vec::<u8>::new());
        for bad in ["0", "zz", "+1", "\u{e9}0", "0 1"] {
            assert_eq!(from_hex(bad), None, "{bad:?}");
        }
    }
}
