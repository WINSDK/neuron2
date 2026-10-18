//! [`Look`]: a saved lighting look, one static colour or a per-key map, and how it is applied.

use crate::layout::KeyLayout;
use anyhow::{Context, Result, bail, ensure};
use n2_data::{ErrorKind, LightingDef, LightingProtocol, Rgb, Store, Subject};
use n2_device::{Device, WriteGate};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// A saved lighting look: one static colour, or a per-key map (LED index -> colour), or both (the
/// colour is the background the keys are painted over).
///
/// On disk colours are `"#rrggbb"` strings and key indices are string map keys, so the TOML form is
/// readable and TOML-safe (`toml` rejects non-string map keys).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Look {
    pub name: String,
    /// Whole-device colour, when set.
    #[serde(default, skip_serializing_if = "Option::is_none", with = "colour_opt")]
    pub colour: Option<Rgb>,
    /// Per-key map; keys are LED indices (row * cols + col).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty", with = "key_map")]
    pub keys: BTreeMap<u16, Rgb>,
}

/// What [`Look::apply`] actually did.
#[derive(Debug, PartialEq)]
pub struct Applied {
    /// The plane the look ended on. `Persist` only for a pure colour on a matrix-era device that
    /// was asked to persist; `Volatile` when persistence was not asked for or the device or look
    /// kind cannot persist (legacy boards have no lighting storage; per-key maps are never
    /// persisted): the look is live but will not survive a power cycle.
    pub store: Store,
}

impl Look {
    /// A whole-device static colour.
    #[must_use]
    pub fn solid(name: &str, colour: Rgb) -> Self {
        Look {
            name: name.to_string(),
            colour: Some(colour),
            keys: BTreeMap::new(),
        }
    }

    /// An empty look (set a colour and/or keys, then apply).
    #[must_use]
    pub fn named(name: &str) -> Self {
        Look {
            name: name.to_string(),
            ..Look::default()
        }
    }

    /// Nothing to apply?
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.colour.is_none() && self.keys.is_empty()
    }

    /// Light the key at LED index `index`.
    pub fn set_key(&mut self, index: u16, colour: Rgb) {
        self.keys.insert(index, colour);
    }

    /// Light a key by its layout name (`"W"`, `"esc"`, `"grave"`).
    pub fn set_named(&mut self, layout: &KeyLayout, key: &str, colour: Rgb) -> Result<()> {
        let index = layout.led_index(key).with_context(|| {
            ErrorKind::BadInput(Subject::Key)
                .error(format!("'{key}' is not a key of layout '{}'", layout.name))
        })?;
        self.set_key(index, colour);
        Ok(())
    }

    /// The row-major frame this look paints on a `l`-shaped matrix: the background colour (black if
    /// unset) with every key overlaid. A key index off the matrix is an error, not a silent drop.
    pub fn frame(&self, l: &LightingDef) -> Result<Vec<Rgb>> {
        let count = l.led_count();
        let mut frame = vec![self.colour.unwrap_or(Rgb::BLACK); count];
        for (&i, &c) in &self.keys {
            let slot = frame
                .get_mut(usize::from(i))
                .with_context(|| format!("LED index {i} is off the {count}-LED matrix"))?;
            *slot = c;
        }
        Ok(frame)
    }

    /// Check the look against a device before touching it.
    pub fn validate(&self, device: &Device) -> Result<()> {
        ensure!(
            !self.is_empty(),
            "look '{}' sets no colour and no keys",
            self.name
        );
        let l = device
            .def
            .lighting
            .as_ref()
            .with_context(|| format!("'{}' has no lighting", device.def.name))?;
        if self.keys.is_empty() {
            ensure!(
                l.effects.contains_key("static"),
                "'{}' has no static effect",
                device.def.name
            );
        } else {
            ensure!(
                l.custom_frame.is_some(),
                "'{}' cannot paint per-key maps (no custom-frame command)",
                device.def.name
            );
            self.frame(l)?;
        }
        Ok(())
    }

    /// Can this look be flashed to the device's onboard memory? Only a pure static colour on a
    /// matrix-era device can.
    #[must_use]
    pub fn can_persist_on(&self, l: &LightingDef) -> bool {
        self.keys.is_empty() && l.protocol == LightingProtocol::Matrix
    }

    /// Apply through the write gate. A pure colour uses the native static effect; a per-key map
    /// paints a custom frame. `store == Persist` is honoured where the hardware can (see
    /// [`Applied::store`]); otherwise the look is applied volatile and says so.
    pub fn apply(&self, gate: &WriteGate<'_>, store: Store) -> Result<Applied> {
        self.validate(gate.device())?;
        let Some(l) = gate.device().def.lighting.as_ref() else {
            bail!("no lighting block")
        };
        let persist = store.is_persist() && self.can_persist_on(l);
        let plane = Store::from_persist(persist);
        match (self.keys.is_empty(), self.colour) {
            (true, Some(colour)) => gate.set_static_colour(colour, plane)?,
            _ => gate.write_frame(&self.frame(l)?)?,
        }
        Ok(Applied {
            store: Store::from_persist(persist),
        })
    }
}

/// `Option<Rgb>` as a `"#rrggbb"` string; also reads a `{ r, g, b }` table.
mod colour_opt {
    use super::{Repr, Rgb};
    use serde::{Deserialize, Deserializer, Serializer, de::Error};

    // serde's `with` fixes this signature.
    #[allow(clippy::ref_option, clippy::trivially_copy_pass_by_ref)]
    pub fn serialize<S: Serializer>(c: &Option<Rgb>, s: S) -> Result<S::Ok, S::Error> {
        match c {
            Some(c) => s.serialize_str(&c.to_hex()),
            None => s.serialize_none(),
        }
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Option<Rgb>, D::Error> {
        Option::<Repr>::deserialize(d)?
            .map(|r| r.into_rgb().map_err(D::Error::custom))
            .transpose()
    }
}

/// `BTreeMap<u16, Rgb>` with string keys and `"#rrggbb"` values.
mod key_map {
    use super::{Repr, Rgb};
    use serde::{Deserialize, Deserializer, Serialize, Serializer, de::Error};
    use std::collections::BTreeMap;

    pub fn serialize<S: Serializer>(m: &BTreeMap<u16, Rgb>, s: S) -> Result<S::Ok, S::Error> {
        m.iter()
            .map(|(k, v)| (k.to_string(), v.to_hex()))
            .collect::<BTreeMap<_, _>>()
            .serialize(s)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<BTreeMap<u16, Rgb>, D::Error> {
        BTreeMap::<String, Repr>::deserialize(d)?
            .into_iter()
            .map(|(k, v)| {
                let index = k
                    .trim()
                    .parse::<u16>()
                    .map_err(|_| D::Error::custom(format!("'{k}' is not an LED index")))?;
                Ok((index, v.into_rgb().map_err(D::Error::custom)?))
            })
            .collect()
    }
}

/// The accepted on-disk spellings of a colour.
#[derive(Deserialize)]
#[serde(untagged)]
enum Repr {
    Hex(String),
    Parts(Rgb),
}

impl Repr {
    fn into_rgb(self) -> std::result::Result<Rgb, String> {
        match self {
            Repr::Hex(s) => {
                Rgb::from_hex(&s).ok_or_else(|| format!("'{s}' is not a #rrggbb colour"))
            }
            Repr::Parts(c) => Ok(c),
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use n2_device::{PollPolicy, builtin_def};
    use n2_testkit::MockDevice;
    use std::sync::Arc;

    fn widow_def() -> LightingDef {
        builtin_def("blackwidow").unwrap().lighting.unwrap()
    }

    fn naga_mock() -> Arc<MockDevice> {
        Arc::new(
            MockDevice::razer(0xA7, "Naga")
                .stateful((0x0F, 0x02), (0x0F, 0x82))
                .answering(0x0F, 0x03, &[]),
        )
    }

    fn widow_mock() -> Arc<MockDevice> {
        Arc::new(
            MockDevice::razer(0x221, "Widow")
                .stateful((0x00, 0x04), (0x00, 0x84))
                .stateful((0x03, 0x0A), (0x03, 0x88))
                .answering(0x03, 0x0B, &[]),
        )
    }

    fn naga_dev(m: &Arc<MockDevice>) -> Device {
        Device::with_transport(builtin_def("naga").unwrap(), 0xA7, Box::new(m.handle()))
            .with_poll(PollPolicy::TEST)
    }

    fn widow_dev(m: &Arc<MockDevice>) -> Device {
        Device::with_transport(
            builtin_def("blackwidow").unwrap(),
            0x221,
            Box::new(m.handle()),
        )
        .with_poll(PollPolicy::TEST)
    }

    #[test]
    fn toml_form_is_readable_and_round_trips() {
        let mut look = Look::solid("night", Rgb::new(16, 0, 32));
        look.set_key(25, Rgb::new(255, 0, 0));
        look.set_key(3, Rgb::new(0, 255, 0));
        let text = toml::to_string(&look).unwrap();
        assert!(text.contains("colour = \"#100020\""), "{text}");
        assert!(text.contains("25 = \"#ff0000\""), "{text}");
        assert_eq!(toml::from_str::<Look>(&text).unwrap(), look);
        // and through the in-memory table form (what embedding formats use)
        let table = toml::Table::try_from(&look).unwrap();
        assert_eq!(table.try_into::<Look>().unwrap(), look);
    }

    #[test]
    fn empty_fields_are_omitted_and_defaulted() {
        let text = toml::to_string(&Look::named("blank")).unwrap();
        assert_eq!(text.trim(), "name = \"blank\"");
        let back: Look = toml::from_str("name = \"blank\"").unwrap();
        assert!(back.is_empty());
    }

    #[test]
    fn table_colours_and_short_hex_are_accepted_garbage_is_not() {
        let l: Look = toml::from_str(
            "name = \"x\"\ncolour = { r = 1, g = 2, b = 3 }\n[keys]\n7 = \"#f80\"\n",
        )
        .unwrap();
        assert_eq!(l.colour, Some(Rgb::new(1, 2, 3)));
        assert_eq!(l.keys[&7], Rgb::new(255, 136, 0));
        for bad in [
            "name = \"x\"\ncolour = \"red\"",
            "name = \"x\"\n[keys]\nesc = \"#ff0000\"",
            "name = \"x\"\n[keys]\n70000 = \"#ff0000\"",
            "name = \"x\"\n[keys]\n1 = \"#ff00\"",
            "colour = \"#ffffff\"",
        ] {
            assert!(toml::from_str::<Look>(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn frame_overlays_keys_on_the_background() {
        let l = widow_def();
        let mut look = Look::solid("x", Rgb::new(1, 1, 1));
        look.set_key(0, Rgb::WHITE);
        look.set_key(131, Rgb::new(9, 9, 9));
        let f = look.frame(&l).unwrap();
        assert_eq!(f.len(), 132);
        assert_eq!(
            (f[0], f[1], f[131]),
            (Rgb::WHITE, Rgb::new(1, 1, 1), Rgb::new(9, 9, 9))
        );
        let mut black = Look::named("k");
        black.set_key(5, Rgb::WHITE);
        assert_eq!(
            black.frame(&l).unwrap()[6],
            Rgb::BLACK,
            "no colour means a black background"
        );
        look.set_key(132, Rgb::WHITE);
        assert!(
            look.frame(&l)
                .unwrap_err()
                .to_string()
                .contains("off the 132-LED matrix")
        );
    }

    #[test]
    fn named_keys_resolve_through_the_layout() {
        let layout = KeyLayout::for_dims(6, 22).unwrap();
        let mut look = Look::named("wasd");
        for k in ["w", "A", "s", "D"] {
            look.set_named(layout, k, Rgb::new(255, 0, 0)).unwrap();
        }
        assert_eq!(
            look.keys.keys().copied().collect::<Vec<_>>(),
            vec![2 * 22 + 3, 3 * 22 + 2, 3 * 22 + 3, 3 * 22 + 4]
        );
        assert!(
            look.set_named(layout, "bogus", Rgb::WHITE)
                .unwrap_err()
                .to_string()
                .contains("not a key")
        );
    }

    #[test]
    fn a_solid_look_uses_the_static_effect() {
        let _l = n2_testkit::lock();
        let m = naga_mock();
        let d = naga_dev(&m);
        let gate = WriteGate::new(&d).unwrap();
        let r = Look::solid("red", Rgb::new(255, 0, 0))
            .apply(&gate, Store::Volatile)
            .unwrap();
        assert_eq!(
            r,
            Applied {
                store: Store::Volatile
            }
        );
        assert_eq!(
            &m.args_sent(0x0F, 2)[0][..9],
            &[0, 4, 1, 0, 0, 1, 255, 0, 0]
        );
        assert!(
            m.args_sent(0x0F, 3).is_empty(),
            "no custom frame for a flat colour"
        );
    }

    #[test]
    fn persist_is_honoured_on_matrix_static_and_degraded_honestly_elsewhere() {
        let _l = n2_testkit::lock();
        let m = naga_mock();
        let d = naga_dev(&m);
        let gate = WriteGate::new(&d).unwrap();
        let r = Look::solid("red", Rgb::new(255, 0, 0))
            .apply(&gate, Store::Persist)
            .unwrap();
        assert_eq!(r.store, Store::Persist);
        assert_eq!(m.args_sent(0x0F, 2).len(), 2);

        // a per-key map is never flashed: applied live, reported as such
        let m2 = naga_mock();
        let d2 = naga_dev(&m2);
        let mut zones = Look::named("zones");
        zones.set_key(0, Rgb::new(0, 0, 255));
        let r = zones
            .apply(&WriteGate::new(&d2).unwrap(), Store::Persist)
            .unwrap();
        assert_eq!(r.store, Store::Volatile);
        assert_eq!(
            &m2.args_sent(0x0F, 3)[0][5..11],
            &[0, 0, 255, 0, 0, 0],
            "zone 0 blue, zone 1 background black"
        );

        // a legacy board has no lighting storage
        let w = widow_mock();
        let wd = widow_dev(&w);
        let r = Look::solid("w", Rgb::WHITE)
            .apply(&WriteGate::new(&wd).unwrap(), Store::Persist)
            .unwrap();
        assert_eq!(r.store, Store::Volatile);
        assert_eq!(w.args_sent(3, 0x0A).len(), 1, "applied once, volatile");
    }

    #[test]
    fn a_keymap_paints_every_row_then_displays() {
        let _l = n2_testkit::lock();
        let w = widow_mock();
        let d = widow_dev(&w);
        let layout = KeyLayout::for_dims(6, 22).unwrap();
        let mut look = Look::solid("bg", Rgb::new(0, 0, 8));
        look.set_named(layout, "ESC", Rgb::new(255, 255, 255))
            .unwrap();
        look.apply(&WriteGate::new(&d).unwrap(), Store::Volatile)
            .unwrap();
        let rows = w.args_sent(3, 0x0B);
        assert_eq!(rows.len(), 6);
        assert_eq!(&rows[0][..4], &[0xFF, 0, 0, 21]);
        assert_eq!(
            &rows[0][4..10],
            &[0, 0, 8, 255, 255, 255],
            "column 1 is ESC over the background"
        );
        assert_eq!(
            &w.args_sent(3, 0x0A)[0][..2],
            &[0x05, 0x00],
            "then the custom frame is displayed"
        );
    }

    #[test]
    fn invalid_looks_are_rejected_before_any_write() {
        let _l = n2_testkit::lock();
        let m = naga_mock();
        let d = naga_dev(&m);
        let gate = WriteGate::new(&d).unwrap();
        assert!(
            Look::named("empty")
                .apply(&gate, Store::Volatile)
                .unwrap_err()
                .to_string()
                .contains("sets no colour")
        );
        let mut off = Look::named("off");
        off.set_key(99, Rgb::WHITE);
        assert!(
            off.apply(&gate, Store::Volatile)
                .unwrap_err()
                .to_string()
                .contains("off the 2-LED matrix")
        );
        assert!(m.asked().is_empty());
        // a device with no lighting at all
        let mut def = builtin_def("naga").unwrap();
        def.lighting = None;
        let bare =
            Device::with_transport(def, 0xA7, Box::new(m.handle())).with_poll(PollPolicy::TEST);
        assert!(
            Look::solid("x", Rgb::WHITE)
                .validate(&bare)
                .unwrap_err()
                .to_string()
                .contains("no lighting")
        );
    }
}
