//! The firmware button-function record (7 bytes: `[category, len, data x5]`, the tail of the
//! `02/0C` payload) and its relation to [`Output`].
//!
//! Categories (ledger `razer/button/function-set`): `00` off, `01` mouse, `02` keyboard
//! `[mods, usage]`, `06` DPI. Only the keyboard layout is confirmed on hardware; the mouse and DPI
//! data bytes below follow the documented layout and are UNVERIFIED (see
//! [`Output::is_hardware_verified`]).

use crate::{Button, DpiStep, MouseButton, Output};
use anyhow::Result;
use n2_device::Device;
use n2_writes::ButtonRecord;

pub const CATEGORY_OFF: u8 = 0x00;
pub const CATEGORY_MOUSE: u8 = 0x01;
pub const CATEGORY_KEYBOARD: u8 = 0x02;
pub const CATEGORY_DPI: u8 = 0x06;

fn mouse_code(b: MouseButton) -> u8 {
    match b {
        MouseButton::Left => 1,
        MouseButton::Right => 2,
        MouseButton::Middle => 3,
        MouseButton::Back => 4,
        MouseButton::Forward => 5,
    }
}

fn dpi_code(s: DpiStep) -> u8 {
    match s {
        DpiStep::Up => 1,
        DpiStep::Down => 2,
        DpiStep::Cycle => 6,
    }
}

/// The factory record of a keyboard button, as firmware reports it (`len` 1, `[00, usage]`).
#[must_use]
pub fn stock(usage: u8) -> ButtonRecord {
    ButtonRecord([CATEGORY_KEYBOARD, 0x01, 0x00, usage, 0, 0, 0])
}

/// The record that makes a button perform `out`.
#[must_use]
pub fn encode(out: Output) -> ButtonRecord {
    ButtonRecord(match out {
        Output::Key { mods, usage } => [CATEGORY_KEYBOARD, 0x02, mods, usage, 0, 0, 0],
        Output::Mouse { button } => [CATEGORY_MOUSE, 0x01, mouse_code(button), 0, 0, 0, 0],
        Output::Dpi { step } => [CATEGORY_DPI, 0x01, dpi_code(step), 0, 0, 0, 0],
    })
}

/// What a record does, when it is one of ours. Accepts the factory keyboard form (`len` 1) too.
/// `None` for off or any category this crate does not model.
#[must_use]
pub fn decode(rec: ButtonRecord) -> Option<Output> {
    let r = rec.0;
    match r[0] {
        CATEGORY_KEYBOARD => {
            let mods = if r[1] == 1 { 0 } else { r[2] };
            (r[3] != 0).then_some(Output::Key { mods, usage: r[3] })
        }
        CATEGORY_MOUSE => MouseButton::ALL
            .iter()
            .find(|b| mouse_code(**b) == r[2])
            .map(|&button| Output::Mouse { button }),
        CATEGORY_DPI => DpiStep::ALL
            .iter()
            .find(|s| dpi_code(**s) == r[2])
            .map(|&step| Output::Dpi { step }),
        _ => None,
    }
}

/// Read one button's function from `profile` (0 = direct/volatile, 1..5 onboard). Reads are
/// ungated; the echoed header is checked by `n2_device::read`.
pub fn read_record(device: &Device, profile: u8, button: Button) -> Result<ButtonRecord> {
    n2_device::read::button_function(device, profile, button.0, false)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn key_record_matches_live_wire_bytes() {
        // Confirmed on hardware (ledger): [02, 02, 00, 0a] types 'g'.
        assert_eq!(
            encode(Output::Key {
                mods: 0,
                usage: 0x0A
            })
            .0,
            [2, 2, 0, 0x0A, 0, 0, 0]
        );
        assert_eq!(
            encode(Output::Key {
                mods: 3,
                usage: 0x16
            })
            .0,
            [2, 2, 3, 0x16, 0, 0, 0]
        );
        assert_eq!(stock(0x1E).0, [2, 1, 0, 0x1E, 0, 0, 0]);
    }

    #[test]
    fn decode_inverts_encode_for_every_output() {
        let mut all = vec![Output::Key {
            mods: 0x82,
            usage: 0x04,
        }];
        all.extend(MouseButton::ALL.map(|button| Output::Mouse { button }));
        all.extend(DpiStep::ALL.map(|step| Output::Dpi { step }));
        for o in all {
            assert_eq!(decode(encode(o)), Some(o), "{o}");
        }
    }

    #[test]
    fn stock_form_decodes_as_unmodified_key() {
        assert_eq!(
            decode(stock(0x1F)),
            Some(Output::Key {
                mods: 0,
                usage: 0x1F
            })
        );
    }

    #[test]
    fn unknown_or_off_records_do_not_decode() {
        assert_eq!(decode(ButtonRecord([0; 7])), None);
        assert_eq!(decode(ButtonRecord([0x0A, 1, 5, 0, 0, 0, 0])), None);
        assert_eq!(decode(ButtonRecord([2, 2, 0, 0, 0, 0, 0])), None);
        assert_eq!(decode(ButtonRecord([1, 1, 99, 0, 0, 0, 0])), None);
    }
}
