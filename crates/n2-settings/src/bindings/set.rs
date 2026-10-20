use crate::bindings::record::{self, decode, encode, read_record};
use crate::bindings::{Button, Output};
use anyhow::{Context, Result, bail};
use n2_data::{ButtonSlot, Capability, DeviceDef, ErrorKind, Store, Subject};
use n2_device::{Device, WriteGate};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fmt;

/// A set of bindings for one device: button -> output.
///
/// Persisted as entries, because TOML map keys must be strings:
///
/// ```toml
/// [[bind]]
/// button = 5
/// to = "ctrl+shift+s"
/// ```
#[derive(Debug, Clone, PartialEq, Default)]
pub struct BindingSet {
    pub binds: BTreeMap<Button, Output>,
}

#[derive(Serialize, Deserialize)]
struct Entry {
    button: u8,
    to: String,
}

#[derive(Serialize, Deserialize)]
struct Repr {
    #[serde(default, rename = "bind")]
    binds: Vec<Entry>,
}

impl From<&BindingSet> for Repr {
    fn from(s: &BindingSet) -> Self {
        Repr {
            binds: s
                .binds
                .iter()
                .map(|(b, o)| Entry {
                    button: b.0,
                    to: o.to_string(),
                })
                .collect(),
        }
    }
}

impl TryFrom<Repr> for BindingSet {
    type Error = String;
    fn try_from(r: Repr) -> Result<Self, String> {
        let mut set = BindingSet::default();
        for e in r.binds {
            let out =
                e.to.parse::<Output>()
                    .map_err(|err| format!("button {}: {err}", e.button))?;
            if set.binds.insert(Button(e.button), out).is_some() {
                return Err(format!("button {} is bound twice", e.button));
            }
        }
        Ok(set)
    }
}

impl Serialize for BindingSet {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        Repr::from(self).serialize(s)
    }
}

impl<'de> Deserialize<'de> for BindingSet {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        BindingSet::try_from(Repr::deserialize(d)?).map_err(serde::de::Error::custom)
    }
}

/// One difference between two sets.
pub enum BindChange {
    Added {
        button: Button,
        to: Output,
    },
    Removed {
        button: Button,
        was: Output,
    },
    Changed {
        button: Button,
        from: Output,
        to: Output,
    },
}

impl fmt::Display for BindChange {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            BindChange::Added { button, to } => write!(f, "button {button}: + {to}"),
            BindChange::Removed { button, was } => write!(f, "button {button}: - {was}"),
            BindChange::Changed { button, from, to } => {
                write!(f, "button {button}: {from} -> {to}")
            }
        }
    }
}

/// What a bulk write did. A partly failed apply reports both sides; nothing is rolled back. A
/// failure keeps its error (and so its [`ErrorKind`]); render it with `{:#}`.
#[derive(Debug, Default)]
pub struct ApplyOutcome {
    /// Buttons written AND verified in every slot of [`ApplyOutcome::slots`].
    pub written: Vec<Button>,
    /// Buttons that were not; a button whose live write landed but whose onboard write failed is
    /// here (its error names the slot).
    pub failed: Vec<(Button, anyhow::Error)>,
    /// The button profiles each write targeted, in write order: the live profile alone, or the
    /// live profile then the onboard slot on a persisted write. What the caller reports as the
    /// plane, so it never claims a slot that was not written.
    pub slots: Vec<ButtonSlot>,
}

impl ApplyOutcome {
    #[must_use]
    pub fn is_clean(&self) -> bool {
        self.failed.is_empty()
    }

    /// The onboard slot this outcome wrote, if any.
    #[must_use]
    pub fn onboard(&self) -> Option<ButtonSlot> {
        self.slots.iter().copied().find(|s| s.is_onboard())
    }
}

/// `live profile` or `live profile + onboard slot N`: how a list of written slots reads.
#[must_use]
pub fn slots_label(slots: &[ButtonSlot]) -> String {
    slots
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join(" + ")
}

/// Write `rec` to `button` in every slot of `slots`, in order, each verified by the gate. Stops at
/// the first slot that fails, so a failed live write never reaches the onboard slot.
fn write_in(
    gate: &WriteGate<'_>,
    button: u8,
    rec: n2_device::ButtonRecord,
    slots: &[ButtonSlot],
) -> Result<()> {
    for &slot in slots {
        gate.write_button(button, rec, slot)?;
    }
    Ok(())
}

impl BindingSet {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Bind `button` to `out`, returning the previous output.
    pub fn bind(&mut self, button: Button, out: Output) -> Option<Output> {
        self.binds.insert(button, out)
    }

    #[must_use]
    pub fn get(&self, button: Button) -> Option<Output> {
        self.binds.get(&button).copied()
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.binds.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.binds.is_empty()
    }

    /// Every reason this set cannot be written to `def`, one string each (empty = valid).
    #[must_use]
    pub fn issues(&self, def: &DeviceDef) -> Vec<String> {
        let mut out = Vec::new();
        if self.binds.is_empty() {
            return out;
        }
        if !def.supports(Capability::ButtonFunction) {
            out.push(format!(
                "{} has no firmware button-function support",
                def.name
            ));
            return out;
        }
        for (b, o) in &self.binds {
            if def.button(b.0).is_none() {
                let known: Vec<String> = def.buttons.iter().map(|s| s.id.to_string()).collect();
                out.push(format!(
                    "button {b} is not on {} (buttons: {})",
                    def.name,
                    known.join(", ")
                ));
            }
            if matches!(o, Output::Key { usage: 0, .. }) {
                out.push(format!("button {b}: key usage 0 is not a key"));
            }
        }
        out
    }

    /// [`issues`](Self::issues) as an error listing all of them. Its kind is `Unsupported` when
    /// the device has no button functions, `BadInput(Button)` when a button is not on the device,
    /// else `BadInput(Key)`.
    pub fn validate(&self, def: &DeviceDef) -> Result<()> {
        let issues = self.issues(def);
        if issues.is_empty() {
            return Ok(());
        }
        let kind = if !def.supports(Capability::ButtonFunction) {
            ErrorKind::Unsupported
        } else if self.binds.keys().any(|b| def.button(b.0).is_none()) {
            ErrorKind::BadInput(Subject::Button)
        } else {
            ErrorKind::BadInput(Subject::Key)
        };
        bail!(kind.error(format!("invalid bindings: {}", issues.join("; "))))
    }

    /// Outputs whose wire encoding is not hardware-confirmed.
    #[must_use]
    pub fn unverified(&self) -> Vec<(Button, Output)> {
        self.binds
            .iter()
            .filter(|(_, o)| !o.is_hardware_verified())
            .map(|(b, o)| (*b, *o))
            .collect()
    }

    /// What it takes to turn `self` into `other`.
    #[must_use]
    pub fn diff(&self, other: &BindingSet) -> Vec<BindChange> {
        let mut out = Vec::new();
        for (&button, &from) in &self.binds {
            match other.binds.get(&button) {
                None => out.push(BindChange::Removed { button, was: from }),
                Some(&to) if to != from => out.push(BindChange::Changed { button, from, to }),
                Some(_) => {}
            }
        }
        for (&button, &to) in &other.binds {
            if !self.binds.contains_key(&button) {
                out.push(BindChange::Added { button, to });
            }
        }
        out.sort_by_key(|c| match c {
            BindChange::Added { button, .. }
            | BindChange::Removed { button, .. }
            | BindChange::Changed { button, .. } => *button,
        });
        out
    }

    /// Strict TOML form (see the type docs).
    pub fn to_toml(&self) -> Result<String> {
        toml::to_string_pretty(self).context("serialising bindings")
    }

    pub fn from_toml(text: &str) -> Result<Self> {
        toml::from_str(text).context("parsing bindings")
    }

    /// Lenient read of a `[bindings]` value: malformed or duplicate entries are dropped and
    /// described in the returned warnings instead of failing the whole set.
    #[must_use]
    pub fn from_value_lossy(v: &toml::Value) -> (Self, Vec<String>) {
        let mut warnings = Vec::new();
        let mut set = BindingSet::default();
        let entries = match v.get("bind") {
            Some(toml::Value::Array(a)) => a.as_slice(),
            Some(_) => {
                warnings.push("bindings: `bind` is not an array of entries; ignoring it".into());
                &[]
            }
            None => &[],
        };
        for (i, item) in entries.iter().enumerate() {
            let entry: Entry = match item.clone().try_into() {
                Ok(e) => e,
                Err(e) => {
                    warnings.push(format!("bindings: entry {i} is malformed ({e}); dropped"));
                    continue;
                }
            };
            match entry.to.parse::<Output>() {
                Ok(out) => {
                    if set.binds.insert(Button(entry.button), out).is_some() {
                        warnings.push(format!(
                            "bindings: button {} listed twice; the later entry wins",
                            entry.button
                        ));
                    }
                }
                Err(e) => warnings.push(format!("bindings: button {}: {e}; dropped", entry.button)),
            }
        }
        (set, warnings)
    }

    /// Write every bind to the device through `gate`, on `store`'s button slots
    /// ([`WriteGate::button_slots`]: the live profile, plus the active onboard slot when
    /// persisting). All-or-nothing up front: the set is validated against the device's button
    /// table (and unverified encodings refused unless `allow_unverified`), and the slots resolved,
    /// before the first write. Per-button write failures are collected, not fatal, and not rolled
    /// back.
    pub fn apply(
        &self,
        gate: &WriteGate<'_>,
        store: Store,
        allow_unverified: bool,
    ) -> Result<ApplyOutcome> {
        self.validate(&gate.device().def)?;
        self.check_unverified(allow_unverified)?;
        let slots = gate.button_slots(store)?;
        self.apply_in(gate, &slots, allow_unverified)
    }

    /// [`apply`](Self::apply) into slots the caller already resolved (e.g. after backing each one
    /// up), in order.
    pub fn apply_in(
        &self,
        gate: &WriteGate<'_>,
        slots: &[ButtonSlot],
        allow_unverified: bool,
    ) -> Result<ApplyOutcome> {
        self.validate(&gate.device().def)?;
        self.check_unverified(allow_unverified)?;
        let mut outcome = ApplyOutcome {
            slots: slots.to_vec(),
            ..ApplyOutcome::default()
        };
        for (&button, &out) in &self.binds {
            match write_in(gate, button.0, encode(out), slots) {
                Ok(()) => outcome.written.push(button),
                Err(e) => outcome.failed.push((button, e)),
            }
        }
        Ok(outcome)
    }

    /// Refuse (kind `Unverified`) when the set holds an encoding that is not hardware-confirmed,
    /// unless `allow_unverified`.
    pub fn check_unverified(&self, allow_unverified: bool) -> Result<()> {
        if !allow_unverified {
            let un = self.unverified();
            if !un.is_empty() {
                let list: Vec<String> = un
                    .iter()
                    .map(|(b, o)| format!("button {b} = {o}"))
                    .collect();
                bail!(ErrorKind::Unverified.error(format!(
                    "{} not hardware-verified on any device yet; pass allow-unverified to write anyway",
                    list.join(", ")
                )));
            }
        }
        Ok(())
    }

    /// Return every button the definition lists to its factory function, on `store`'s button
    /// slots (see [`apply`](Self::apply)).
    pub fn restore_stock(gate: &WriteGate<'_>, store: Store) -> Result<ApplyOutcome> {
        let def = &gate.device().def;
        if def.buttons.is_empty() {
            bail!(
                ErrorKind::Unsupported.error(format!("{} lists no reassignable buttons", def.name))
            );
        }
        let slots = gate.button_slots(store)?;
        let mut outcome = ApplyOutcome {
            slots: slots.clone(),
            ..ApplyOutcome::default()
        };
        for spec in &def.buttons {
            match write_in(gate, spec.id, record::stock(spec.stock_usage), &slots) {
                Ok(()) => outcome.written.push(Button(spec.id)),
                Err(e) => outcome.failed.push((Button(spec.id), e)),
            }
        }
        Ok(outcome)
    }

    /// Read every listed button from `slot`. Records this crate cannot express (off, macro, other
    /// categories) are left out and named in the warnings.
    pub fn capture(device: &Device, slot: ButtonSlot) -> Result<(Self, Vec<String>)> {
        let mut set = BindingSet::default();
        let mut warnings = Vec::new();
        for spec in &device.def.buttons {
            let rec = read_record(device, slot, Button(spec.id))?;
            match decode(rec) {
                Some(o) => {
                    set.binds.insert(Button(spec.id), o);
                }
                None => warnings.push(format!(
                    "button {}: unmodelled record {:02x?}",
                    spec.id, rec.0
                )),
            }
        }
        Ok((set, warnings))
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::bindings::{DpiStep, MouseButton};
    use n2_data::{ButtonSpec, CommandSpec, ControlInterface, Custody, DefOrigin, Mode};

    fn def(with_cmds: bool) -> DeviceDef {
        let cmd = |class, id| CommandSpec {
            class,
            id,
            size: 0x0A,
            args: Vec::new(),
            transaction_id: None,
        };
        let mut commands = BTreeMap::new();
        if with_cmds {
            commands.insert("set_button_function".to_string(), cmd(2, 0x0C));
            commands.insert("button_function".to_string(), cmd(2, 0x8C));
        }
        DeviceDef {
            name: "Test Mouse".into(),
            codename: "t".into(),
            origin: DefOrigin::Builtin,
            vendor_id: 0x1532,
            transaction_id: 0x1f,
            stream_wait_us: 0,
            modes: vec![Mode {
                name: "wired".into(),
                product_id: 0xa7,
            }],
            event_alias_pids: Vec::new(),
            control_interface: ControlInterface {
                usage_page: 1,
                usage: 2,
                feature_report_len: 91,
            },
            commands,
            lighting: None,
            side_plates: None,
            buttons: vec![
                ButtonSpec {
                    id: 5,
                    stock_usage: 0x1e,
                },
                ButtonSpec {
                    id: 6,
                    stock_usage: 0x1f,
                },
            ],
            onboard_profiles: 0,
            custody: Custody::Firmware,
        }
    }

    fn key(s: &str) -> Output {
        s.parse().unwrap()
    }

    #[test]
    fn toml_round_trips_with_string_keys() {
        let mut s = BindingSet::new();
        s.bind(Button(5), key("ctrl+shift+s"));
        s.bind(
            Button(0x4b),
            Output::Mouse {
                button: MouseButton::Back,
            },
        );
        s.bind(
            Button(6),
            Output::Dpi {
                step: DpiStep::Cycle,
            },
        );
        let text = s.to_toml().unwrap();
        assert!(
            text.contains("[[bind]]") && text.contains("to = \"ctrl+shift+s\""),
            "{text}"
        );
        assert_eq!(BindingSet::from_toml(&text).unwrap(), s);
    }

    #[test]
    fn empty_set_round_trips() {
        let s = BindingSet::new();
        assert_eq!(BindingSet::from_toml(&s.to_toml().unwrap()).unwrap(), s);
    }

    #[test]
    fn strict_parse_rejects_duplicates_and_bad_outputs() {
        let dup = "[[bind]]\nbutton = 5\nto = \"a\"\n[[bind]]\nbutton = 5\nto = \"b\"\n";
        assert!(BindingSet::from_toml(dup).is_err());
        assert!(BindingSet::from_toml("[[bind]]\nbutton = 5\nto = \"mouse:wheel\"\n").is_err());
    }

    #[test]
    fn lossy_parse_keeps_good_entries_and_warns() {
        let v: toml::Value = toml::from_str(
            "[[bind]]\nbutton = 5\nto = \"a\"\n[[bind]]\nbutton = 6\nto = \"nonsense\"\n[[bind]]\nbutton = \"x\"\nto = \"b\"\n",
        )
        .unwrap();
        let (set, warnings) = BindingSet::from_value_lossy(&v);
        assert_eq!(set.len(), 1);
        assert_eq!(set.get(Button(5)), Some(key("a")));
        assert_eq!(warnings.len(), 2, "{warnings:?}");
    }

    #[test]
    fn validation_checks_the_button_table_and_capability() {
        let mut s = BindingSet::new();
        s.bind(Button(5), key("a"));
        assert!(s.validate(&def(true)).is_ok());
        s.bind(Button(9), key("b"));
        let err = s.validate(&def(true)).unwrap_err();
        assert_eq!(
            n2_data::kind_of(&err),
            Some(ErrorKind::BadInput(Subject::Button))
        );
        assert_eq!(
            n2_data::kind_of(&s.validate(&def(false)).unwrap_err()),
            Some(ErrorKind::Unsupported)
        );
        assert!(s.issues(&def(false))[0].contains("no firmware button-function"));
        assert!(BindingSet::new().validate(&def(false)).is_ok());
        let mut z = BindingSet::new();
        z.bind(Button(5), Output::Key { mods: 0, usage: 0 });
        assert!(!z.issues(&def(true)).is_empty());
    }

    #[test]
    fn diff_is_ordered_and_minimal() {
        let mut a = BindingSet::new();
        a.bind(Button(5), key("a"));
        a.bind(Button(6), key("b"));
        let mut b = BindingSet::new();
        b.bind(Button(5), key("a"));
        b.bind(Button(6), key("c"));
        b.bind(Button(2), key("d"));
        let d = a.diff(&b);
        assert_eq!(d.len(), 2);
        assert!(matches!(
            d[0],
            BindChange::Added {
                button: Button(2),
                ..
            }
        ));
        assert!(matches!(
            d[1],
            BindChange::Changed {
                button: Button(6),
                ..
            }
        ));
        assert!(a.diff(&a).is_empty());
        assert_eq!(d[1].to_string(), "button 6: b -> c");
    }

    #[test]
    fn unverified_lists_non_key_outputs() {
        let mut s = BindingSet::new();
        s.bind(Button(5), key("a"));
        s.bind(Button(6), Output::Dpi { step: DpiStep::Up });
        assert_eq!(
            s.unverified(),
            vec![(Button(6), Output::Dpi { step: DpiStep::Up })]
        );
    }
}
