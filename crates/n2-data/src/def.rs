//! The device definition model (`devices/*.toml`). Pure data plus read-only queries; loading,
//! the registry and PID resolution live in `n2-device`.

use crate::Capability;
use serde::Deserialize;
use std::collections::BTreeMap;

/// A single vendor command: class / id / requested data size, plus any fixed leading argument
/// bytes (e.g. varstore + `led_id` for lighting).
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct CommandSpec {
    pub class: u8,
    pub id: u8,
    pub size: u8,
    #[serde(default)]
    pub args: Vec<u8>,
    /// Optional per-command `transaction_id` override; `None` uses [`DeviceDef::transaction_id`].
    #[serde(default)]
    pub transaction_id: Option<u8>,
}

/// One USB link-mode personality (wired / dongle / bluetooth) with its PID.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Mode {
    pub name: String,
    pub product_id: u16,
}

/// How to pick the vendor control collection out of a composite device.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct ControlInterface {
    pub usage_page: u16,
    pub usage: u16,
    pub feature_report_len: u16,
}

/// Where a def was loaded from. Builtin/Curated are board-verified and never rewritten; Auto is
/// synthesized and may be improved in place. A load fact, never file content.
#[derive(Debug, Clone, PartialEq, Default)]
pub enum DefOrigin {
    #[default]
    Builtin,
    Curated,
    Auto,
}

/// Which device mode neuron keeps the device in while writing.
#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Custody {
    /// Driver mode (`0x03`): the device only honours host writes there.
    #[default]
    Driver,
    /// Normal mode (`0x00`): writes land without driver mode; firmware button functions stay live.
    Firmware,
}

/// One firmware-assignable button: its on-device id and the keyboard usage it emits stock.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ButtonSpec {
    pub id: u8,
    /// HID keyboard usage the button emits with factory settings.
    pub stock_usage: u8,
}

/// Lighting wire dialect.
#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LightingProtocol {
    /// class 0x03 - older keyboards (effect-first, row-addressed custom frames).
    Legacy,
    /// class 0x0F - newer devices (per-LED matrix).
    Matrix,
}

fn default_custom_id() -> u8 {
    0x05
}

/// Per-device lighting wiring (`[lighting]`). Semantics live in `n2_settings::look` and `n2_device::writes::lightwire`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct LightingDef {
    pub protocol: LightingProtocol,
    pub rows: u8,
    pub cols: u8,
    /// 0x00 = volatile (NOSTORE), 0x01 = persist (VARSTORE).
    #[serde(default)]
    pub varstore: u8,
    /// LED id / zone the whole-device effect targets (matrix devices).
    #[serde(default)]
    pub led_id: u8,
    /// effect name -> firmware effect-id byte.
    #[serde(default)]
    pub effects: BTreeMap<String, u8>,
    /// Effect-id that DISPLAYS a written custom frame (0x05 standard, 0x08 extended matrix).
    #[serde(default = "default_custom_id")]
    pub custom_id: u8,
    /// Command to set a whole-device effect.
    pub effect: CommandSpec,
    /// Command to set one custom frame row.
    #[serde(default)]
    pub custom_frame: Option<CommandSpec>,
    /// Command to set brightness.
    #[serde(default)]
    pub brightness: Option<CommandSpec>,
}

impl LightingDef {
    #[must_use]
    pub fn led_count(&self) -> usize {
        usize::from(self.rows) * usize::from(self.cols)
    }
}

/// A complete device definition (the unit you add to support a new device).
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct DeviceDef {
    pub name: String,
    pub codename: String,
    /// Load provenance; `serde(skip)`, stamped by the registry from the directory.
    #[serde(skip)]
    pub origin: DefOrigin,
    pub vendor_id: u16,
    pub transaction_id: u8,
    /// Microseconds to wait between a feature SET and the GET that drains its reply.
    #[serde(default)]
    pub stream_wait_us: u64,
    pub modes: Vec<Mode>,
    /// PIDs that carry this device's events but are not the device itself (receiver sidebands).
    #[serde(default)]
    pub event_alias_pids: Vec<u16>,
    pub control_interface: ControlInterface,
    pub commands: BTreeMap<String, CommandSpec>,
    #[serde(default)]
    pub lighting: Option<LightingDef>,
    /// Swappable side-plate id -> label map (labels for plate-specific button banks).
    #[serde(default)]
    pub side_plates: Option<BTreeMap<String, String>>,
    /// Buttons whose function the firmware can reassign (`[[buttons]]`).
    #[serde(default)]
    pub buttons: Vec<ButtonSpec>,
    /// How many onboard button-profile slots the firmware has (`1..=N`, at most
    /// `ButtonSlot::MAX_ONBOARD`). `0` (the default) declares none: button writes are then
    /// live-profile only and a persisted button write is refused.
    #[serde(default)]
    pub onboard_profiles: u8,
    #[serde(default)]
    pub custody: Custody,
}

impl DeviceDef {
    pub fn product_ids(&self) -> impl Iterator<Item = u16> + '_ {
        self.modes.iter().map(|m| m.product_id)
    }

    /// Every pid whose events belong to this device: link-mode pids plus receiver aliases.
    pub fn owned_event_pids(&self) -> impl Iterator<Item = u16> + '_ {
        self.product_ids()
            .chain(self.event_alias_pids.iter().copied())
    }

    #[must_use]
    pub fn mode_for(&self, pid: u16) -> Option<&Mode> {
        self.modes.iter().find(|m| m.product_id == pid)
    }

    #[must_use]
    pub fn command(&self, name: &str) -> Option<&CommandSpec> {
        self.commands.get(name)
    }

    #[must_use]
    pub fn has_command(&self, name: &str) -> bool {
        self.commands.contains_key(name)
    }

    /// Is the HID collection (`usage_page`, `usage`, `feature_len`) this def's control pipe?
    #[must_use]
    pub fn matches_control_parts(&self, usage_page: u16, usage: u16, feature_len: u16) -> bool {
        let c = &self.control_interface;
        c.usage_page == usage_page && c.usage == usage && c.feature_report_len == feature_len
    }

    #[must_use]
    pub fn has_side_plates(&self) -> bool {
        self.side_plates.is_some()
    }

    #[must_use]
    pub fn side_plate_label(&self, id: u8) -> Option<&str> {
        self.side_plates
            .as_ref()?
            .get(&id.to_string())
            .map(String::as_str)
    }

    /// Button spec by on-device id.
    #[must_use]
    pub fn button(&self, id: u8) -> Option<&ButtonSpec> {
        self.buttons.iter().find(|b| b.id == id)
    }

    /// Does the device have button profile `slot`? The direct profile always exists; an onboard
    /// slot must be within `1..=onboard_profiles` (and never above `ButtonSlot::MAX_ONBOARD`).
    #[must_use]
    pub fn has_button_slot(&self, slot: crate::ButtonSlot) -> bool {
        match slot {
            crate::ButtonSlot::Direct => true,
            crate::ButtonSlot::Onboard(n) => {
                n >= 1 && n <= self.onboard_profiles.min(crate::ButtonSlot::MAX_ONBOARD)
            }
        }
    }

    /// Does the device expose `cap`? True iff every required command is present (plus the
    /// lighting block where required). `SetBrightness` is also satisfied by a lighting-block
    /// brightness spec (the legacy keyboard path).
    #[must_use]
    pub fn supports(&self, cap: Capability) -> bool {
        if cap == Capability::SetBrightness
            && self
                .lighting
                .as_ref()
                .is_some_and(|l| l.brightness.is_some())
        {
            return true;
        }
        cap.required_commands().all(|c| self.has_command(c))
            && (!cap.requires_lighting() || self.lighting.is_some())
    }

    /// Any operable control surface (a command, or a lighting block)?
    #[must_use]
    pub fn is_operable(&self) -> bool {
        !self.commands.is_empty() || self.lighting.is_some()
    }

    /// Every capability this device exposes.
    #[must_use]
    pub fn capabilities(&self) -> Vec<Capability> {
        Capability::ALL
            .iter()
            .copied()
            .filter(|&c| self.supports(c))
            .collect()
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    fn cmd(class: u8, id: u8) -> CommandSpec {
        CommandSpec {
            class,
            id,
            size: 1,
            args: vec![],
            transaction_id: None,
        }
    }

    fn def() -> DeviceDef {
        DeviceDef {
            name: "Test".into(),
            codename: "t".into(),
            origin: DefOrigin::Builtin,
            vendor_id: 0x1532,
            transaction_id: 0x1f,
            stream_wait_us: 0,
            modes: vec![
                Mode {
                    name: "wired".into(),
                    product_id: 0xa7,
                },
                Mode {
                    name: "dongle".into(),
                    product_id: 0xa8,
                },
            ],
            event_alias_pids: vec![0x529],
            control_interface: ControlInterface {
                usage_page: 1,
                usage: 2,
                feature_report_len: 91,
            },
            commands: BTreeMap::from([("dpi".into(), cmd(4, 0x85)), ("set_dpi".into(), cmd(4, 5))]),
            lighting: None,
            side_plates: Some(BTreeMap::from([("2".into(), "2-button".into())])),
            buttons: vec![ButtonSpec {
                id: 5,
                stock_usage: 0x1e,
            }],
            onboard_profiles: 0,
            custody: Custody::Firmware,
        }
    }

    #[test]
    fn button_slots_follow_the_declared_onboard_count() {
        use crate::ButtonSlot;
        let mut d = def();
        assert!(d.has_button_slot(ButtonSlot::Direct));
        assert!(!d.has_button_slot(ButtonSlot::Onboard(1)), "none declared");
        d.onboard_profiles = 3;
        assert!(d.has_button_slot(ButtonSlot::Onboard(1)));
        assert!(d.has_button_slot(ButtonSlot::Onboard(3)));
        assert!(!d.has_button_slot(ButtonSlot::Onboard(4)));
        assert!(!d.has_button_slot(ButtonSlot::Onboard(0)));
        d.onboard_profiles = 9;
        assert!(!d.has_button_slot(ButtonSlot::Onboard(6)), "capped at 5");
    }

    #[test]
    fn pid_queries() {
        let d = def();
        assert_eq!(d.product_ids().collect::<Vec<_>>(), vec![0xa7, 0xa8]);
        assert_eq!(
            d.owned_event_pids().collect::<Vec<_>>(),
            vec![0xa7, 0xa8, 0x529]
        );
        assert_eq!(d.mode_for(0xa8).map(|m| m.name.as_str()), Some("dongle"));
        assert!(d.mode_for(0x529).is_none());
    }

    #[test]
    fn capabilities_follow_commands_and_lighting() {
        let mut d = def();
        assert_eq!(d.capabilities(), vec![Capability::Dpi, Capability::SetDpi]);
        assert!(!d.supports(Capability::Lighting));
        d.lighting = Some(LightingDef {
            protocol: LightingProtocol::Legacy,
            rows: 6,
            cols: 22,
            varstore: 0,
            led_id: 0,
            effects: BTreeMap::new(),
            custom_id: 5,
            effect: cmd(3, 0xa),
            custom_frame: None,
            brightness: Some(cmd(3, 3)),
        });
        assert!(d.supports(Capability::Lighting));
        assert!(
            d.supports(Capability::SetBrightness),
            "via the lighting block"
        );
        assert_eq!(d.lighting.as_ref().map(LightingDef::led_count), Some(132));
    }

    #[test]
    fn control_match_side_plates_and_buttons() {
        let d = def();
        assert!(d.matches_control_parts(1, 2, 91));
        assert!(!d.matches_control_parts(1, 2, 90));
        assert_eq!(d.side_plate_label(2), Some("2-button"));
        assert_eq!(d.side_plate_label(9), None);
        assert_eq!(d.button(5).map(|b| b.stock_usage), Some(0x1e));
        assert!(d.is_operable());
    }
}
