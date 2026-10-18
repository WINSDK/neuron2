use crate::bindings::key;
use anyhow::{Error, bail};
use n2_data::{ErrorKind, Subject};
use std::fmt;
use std::str::FromStr;

/// An on-device button id (`ButtonSpec::id` in the device definition).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Button(pub u8);

impl fmt::Display for Button {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

impl FromStr for Button {
    type Err = Error;
    /// Decimal (`5`) or hex (`0x4b`).
    fn from_str(s: &str) -> Result<Self, Error> {
        let s = s.trim();
        let parsed = match s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
            Some(h) => u8::from_str_radix(h, 16),
            None => s.parse::<u8>(),
        };
        match parsed {
            Ok(v) => Ok(Button(v)),
            Err(_) => bail!(ErrorKind::BadInput(Subject::Button).error(format!(
                "'{s}' is not a button id (0-255, decimal or 0x hex)"
            ))),
        }
    }
}

/// A mouse button a binding can emit.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum MouseButton {
    Left,
    Right,
    Middle,
    Back,
    Forward,
}

impl MouseButton {
    pub const ALL: [MouseButton; 5] = [
        MouseButton::Left,
        MouseButton::Right,
        MouseButton::Middle,
        MouseButton::Back,
        MouseButton::Forward,
    ];

    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            MouseButton::Left => "left",
            MouseButton::Right => "right",
            MouseButton::Middle => "middle",
            MouseButton::Back => "back",
            MouseButton::Forward => "forward",
        }
    }
}

/// A DPI-step action performed by the firmware.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum DpiStep {
    Up,
    Down,
    Cycle,
}

impl DpiStep {
    pub const ALL: [DpiStep; 3] = [DpiStep::Up, DpiStep::Down, DpiStep::Cycle];

    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            DpiStep::Up => "up",
            DpiStep::Down => "down",
            DpiStep::Cycle => "cycle",
        }
    }
}

/// What a button does once bound. These are exactly the actions firmware memory can express.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Output {
    /// A keyboard key with modifiers (`mods` = HID modifier bitmask, `usage` = HID usage id).
    Key { mods: u8, usage: u8 },
    /// A mouse button.
    Mouse { button: MouseButton },
    /// A DPI-step action.
    Dpi { step: DpiStep },
}

impl Output {
    /// Whether the wire encoding of this output was confirmed on hardware. Only keyboard
    /// records were; mouse-button and DPI records follow the documented category layout and are
    /// refused unless the caller opts in.
    #[must_use]
    pub fn is_hardware_verified(&self) -> bool {
        matches!(self, Output::Key { .. })
    }
}

/// Text form: `ctrl+shift+s`, `mouse:left`, `dpi:cycle`. [`FromStr`] is its inverse.
impl fmt::Display for Output {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Output::Key { mods, usage } => f.write_str(&key::format_key(*mods, *usage)),
            Output::Mouse { button } => write!(f, "mouse:{}", button.name()),
            Output::Dpi { step } => write!(f, "dpi:{}", step.name()),
        }
    }
}

impl FromStr for Output {
    type Err = Error;
    fn from_str(s: &str) -> Result<Self, Error> {
        let t = s.trim();
        let lower = t.to_ascii_lowercase();
        if let Some(rest) = lower.strip_prefix("mouse:") {
            return match MouseButton::ALL.iter().find(|b| b.name() == rest.trim()) {
                Some(&button) => Ok(Output::Mouse { button }),
                None => bail!(ErrorKind::BadInput(Subject::Output).error(format!(
                    "unknown mouse button '{rest}' (left, right, middle, back, forward)"
                ))),
            };
        }
        if let Some(rest) = lower.strip_prefix("dpi:") {
            return match DpiStep::ALL.iter().find(|d| d.name() == rest.trim()) {
                Some(&step) => Ok(Output::Dpi { step }),
                None => bail!(
                    ErrorKind::BadInput(Subject::Output)
                        .error(format!("unknown DPI action '{rest}' (up, down, cycle)"))
                ),
            };
        }
        let (mods, usage) = key::parse_key(t)?;
        Ok(Output::Key { mods, usage })
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn button_parses_decimal_and_hex() {
        assert_eq!("5".parse::<Button>().unwrap(), Button(5));
        assert_eq!("0x4b".parse::<Button>().unwrap(), Button(0x4b));
        assert!("300".parse::<Button>().is_err());
        assert!("x".parse::<Button>().is_err());
    }

    #[test]
    fn output_text_round_trips() {
        for s in [
            "ctrl+shift+s",
            "mouse:back",
            "dpi:cycle",
            "f13",
            "alt+f4",
            "a",
        ] {
            let o: Output = s.parse().unwrap();
            assert_eq!(o.to_string(), s, "{s}");
            assert_eq!(o.to_string().parse::<Output>().unwrap(), o);
        }
    }

    #[test]
    fn only_keys_are_hardware_verified() {
        assert!("a".parse::<Output>().unwrap().is_hardware_verified());
        assert!(
            !"mouse:left"
                .parse::<Output>()
                .unwrap()
                .is_hardware_verified()
        );
        assert!(!"dpi:up".parse::<Output>().unwrap().is_hardware_verified());
    }

    #[test]
    fn bad_outputs_are_refused() {
        assert!("mouse:wheel".parse::<Output>().is_err());
        assert!("dpi:sideways".parse::<Output>().is_err());
        assert!("".parse::<Output>().is_err());
        assert!("ctrl+".parse::<Output>().is_err());
        assert!("a+b".parse::<Output>().is_err());
    }
}
