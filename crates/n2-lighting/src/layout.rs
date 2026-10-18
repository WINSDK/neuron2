//! Key layouts as DATA: which LED cell a key name lights on a keyboard matrix. Layout files live in
//! `layouts/*.toml` and are embedded with `include_str!` (no build script). A device is matched to a
//! layout by its lighting matrix dimensions.

use n2_data::LightingDef;
use serde::Deserialize;
use std::collections::BTreeMap;
use std::sync::OnceLock;

/// The embedded layout sources.
const EMBEDDED: &[&str] = &[include_str!("../layouts/razer-ansi-6x22.toml")];

/// One keyboard layout: matrix dimensions and the cell of every named key.
#[derive(Deserialize)]
pub struct KeyLayout {
    pub name: String,
    pub rows: u8,
    pub cols: u8,
    /// Canonical key name -> `[row, col]`.
    pub keys: BTreeMap<String, [u8; 2]>,
    /// Alternative spelling -> canonical key name.
    #[serde(default)]
    pub aliases: BTreeMap<String, String>,
}

impl KeyLayout {
    /// Every embedded layout (a layout that fails to parse is a build defect, caught by the tests).
    #[must_use]
    pub fn all() -> &'static [KeyLayout] {
        static ALL: OnceLock<Vec<KeyLayout>> = OnceLock::new();
        ALL.get_or_init(|| {
            EMBEDDED
                .iter()
                .filter_map(|s| toml::from_str::<KeyLayout>(s).ok())
                .collect()
        })
    }

    /// The layout whose matrix is `rows x cols`.
    #[must_use]
    pub fn for_dims(rows: u8, cols: u8) -> Option<&'static KeyLayout> {
        Self::all()
            .iter()
            .find(|l| l.rows == rows && l.cols == cols)
    }

    /// The layout for a device's lighting matrix.
    #[must_use]
    pub fn for_lighting(l: &LightingDef) -> Option<&'static KeyLayout> {
        Self::for_dims(l.rows, l.cols)
    }

    /// Resolve a key name or alias (ASCII case-insensitive) to its `(row, col)` cell.
    #[must_use]
    pub fn cell(&self, name: &str) -> Option<(u8, u8)> {
        let upper = name.trim().to_ascii_uppercase();
        let canonical = self.aliases.get(&upper).unwrap_or(&upper);
        self.keys.get(canonical).map(|&[r, c]| (r, c))
    }

    /// The LED index (`row * cols + col`) of a key.
    #[must_use]
    pub fn led_index(&self, name: &str) -> Option<u16> {
        let (r, c) = self.cell(name)?;
        Some(u16::from(r) * u16::from(self.cols) + u16::from(c))
    }

    /// Canonical key names in reading order (row 0 to the last, left to right).
    #[must_use]
    pub fn key_names(&self) -> Vec<&str> {
        let mut v: Vec<(&[u8; 2], &str)> = self
            .keys
            .iter()
            .map(|(n, cell)| (cell, n.as_str()))
            .collect();
        v.sort_unstable();
        v.into_iter().map(|(_, n)| n).collect()
    }

    /// The canonical name of the key at `index`, if any.
    #[must_use]
    pub fn key_at(&self, index: u16) -> Option<&str> {
        let cols = u16::from(self.cols).max(1);
        let cell = [
            u8::try_from(index / cols).ok()?,
            u8::try_from(index % cols).ok()?,
        ];
        self.keys
            .iter()
            .find(|(_, c)| **c == cell)
            .map(|(n, _)| n.as_str())
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    fn ansi() -> &'static KeyLayout {
        KeyLayout::for_dims(6, 22).unwrap()
    }

    #[test]
    fn embedded_layouts_parse_and_are_geometrically_sound() {
        assert_eq!(
            KeyLayout::all().len(),
            EMBEDDED.len(),
            "every embedded layout parses"
        );
        for l in KeyLayout::all() {
            let mut seen = BTreeSet::new();
            for (name, [r, c]) in &l.keys {
                assert!(
                    *r < l.rows && *c < l.cols,
                    "{}: {name} is off the matrix",
                    l.name
                );
                assert!(
                    seen.insert((*r, *c)),
                    "{}: two keys share cell ({r},{c})",
                    l.name
                );
                assert_eq!(
                    name,
                    &name.to_ascii_uppercase(),
                    "canonical names are upper case"
                );
            }
            for (alias, target) in &l.aliases {
                assert!(
                    l.keys.contains_key(target),
                    "{}: alias {alias} -> unknown {target}",
                    l.name
                );
                assert!(
                    !l.keys.contains_key(alias),
                    "{}: alias {alias} shadows a key",
                    l.name
                );
            }
        }
    }

    #[test]
    fn known_keys_land_on_their_hardware_verified_cells() {
        let l = ansi();
        for (name, cell) in [
            ("ESC", (0, 1)),
            ("W", (2, 3)),
            ("SPACE", (5, 7)),
            ("ENTER", (3, 14)),
            ("NUMENTER", (4, 21)),
            ("M6", (0, 0)),
        ] {
            assert_eq!(l.cell(name), Some(cell), "{name}");
        }
        assert_eq!(l.keys.len(), 111);
    }

    #[test]
    fn names_are_case_insensitive_and_aliases_resolve() {
        let l = ansi();
        assert_eq!(l.cell("esc"), l.cell("ESC"));
        assert_eq!(l.cell(" w "), Some((2, 3)));
        assert_eq!(l.cell("grave"), l.cell("BACKTICK"));
        assert_eq!(l.cell("-"), l.cell("MINUS"));
        assert_eq!(l.cell("\\"), l.cell("BACKSLASH"));
        assert_eq!(l.cell("nonsense"), None);
        assert_eq!(l.cell(""), None);
    }

    #[test]
    fn led_index_and_key_at_are_inverse() {
        let l = ansi();
        assert_eq!(l.led_index("ESC"), Some(1));
        assert_eq!(l.led_index("W"), Some(2 * 22 + 3));
        for name in l.key_names() {
            let i = l.led_index(name).unwrap();
            assert_eq!(l.key_at(i), Some(name));
        }
        assert_eq!(l.key_at(2), None, "an empty cell");
        assert_eq!(l.key_at(9999), None);
    }

    #[test]
    fn reading_order_walks_rows_then_columns() {
        let names = ansi().key_names();
        assert_eq!(names.first(), Some(&"M6"));
        assert_eq!(names.last(), Some(&"NUMDECIMAL"));
        assert!(names.iter().position(|n| *n == "ESC") < names.iter().position(|n| *n == "F1"));
        assert!(names.iter().position(|n| *n == "F12") < names.iter().position(|n| *n == "M1"));
    }

    #[test]
    fn dimensions_select_a_layout() {
        assert_eq!(ansi().name, "razer-ansi-6x22");
        assert!(
            KeyLayout::for_dims(1, 2).is_none(),
            "a mouse zone pair has no key names"
        );
        let def = n2_device::builtin_def("blackwidow").unwrap();
        assert!(KeyLayout::for_lighting(def.lighting.as_ref().unwrap()).is_some());
        let naga = n2_device::builtin_def("naga").unwrap();
        assert!(KeyLayout::for_lighting(naga.lighting.as_ref().unwrap()).is_none());
    }
}
