//! 24-bit colour.

use serde::Deserialize;

/// 24-bit colour.
#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
pub struct Rgb {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

impl Rgb {
    pub const BLACK: Rgb = Rgb::new(0, 0, 0);
    pub const WHITE: Rgb = Rgb::new(255, 255, 255);

    #[must_use]
    pub const fn new(r: u8, g: u8, b: u8) -> Self {
        Rgb { r, g, b }
    }

    /// Scale brightness by a 0..=100 percentage (values above 100 clamp to 100).
    #[must_use]
    pub fn scale(self, pct: u8) -> Rgb {
        let p = u16::from(pct.min(100));
        let m = |x: u8| (u16::from(x) * p / 100) as u8;
        Rgb {
            r: m(self.r),
            g: m(self.g),
            b: m(self.b),
        }
    }

    /// Parse `#rrggbb`, `rrggbb`, or `#rgb` (case-insensitive).
    #[must_use]
    pub fn from_hex(s: &str) -> Option<Rgb> {
        let h = s.strip_prefix('#').unwrap_or(s);
        if !h.is_ascii() {
            return None;
        }
        let byte = |i: usize| u8::from_str_radix(h.get(i..i + 2)?, 16).ok();
        match h.len() {
            6 => Some(Rgb::new(byte(0)?, byte(2)?, byte(4)?)),
            3 => {
                let nib = |i: usize| u8::from_str_radix(h.get(i..=i)?, 16).ok().map(|n| n * 17);
                Some(Rgb::new(nib(0)?, nib(1)?, nib(2)?))
            }
            _ => None,
        }
    }

    /// Lowercase `#rrggbb`.
    #[must_use]
    pub fn to_hex(self) -> String {
        format!("#{:02x}{:02x}{:02x}", self.r, self.g, self.b)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn scale_is_a_percentage_and_clamps() {
        assert_eq!(Rgb::new(200, 100, 50).scale(50), Rgb::new(100, 50, 25));
        assert_eq!(Rgb::new(200, 100, 50).scale(0), Rgb::BLACK);
        assert_eq!(Rgb::new(200, 100, 50).scale(250), Rgb::new(200, 100, 50));
    }

    #[test]
    fn hex_round_trip_and_rejects_garbage() {
        assert_eq!(Rgb::from_hex("#FF8000"), Some(Rgb::new(255, 128, 0)));
        assert_eq!(Rgb::from_hex("ff8000"), Some(Rgb::new(255, 128, 0)));
        assert_eq!(Rgb::from_hex("#f80"), Some(Rgb::new(255, 136, 0)));
        assert_eq!(Rgb::new(1, 2, 255).to_hex(), "#0102ff");
        for bad in ["", "#", "#12345", "#gg0000", "#12345é", "1234567"] {
            assert_eq!(Rgb::from_hex(bad), None, "{bad:?}");
        }
    }
}
