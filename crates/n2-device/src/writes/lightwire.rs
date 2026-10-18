//! Pure lighting report builders: the byte layouts of the static-colour effect, custom-frame rows and
//! the custom-frame display command, for both Chroma eras. Semantics are in code; opcodes, dimensions
//! and effect ids come from the device's `[lighting]` block. Nothing here talks to a device; the
//! gate sends what these build.

use crate::device::SetterCall;
use n2_data::{LightingDef, LightingProtocol, Rgb};
use n2_wire::ARGS_LEN;

/// Lighting classes a lighting report may address: legacy (0x03) and matrix (0x0F).
pub const LIGHTING_CLASSES: [u8; 2] = [0x03, 0x0F];

/// A built lighting command, not yet on the wire.
#[derive(Clone)]
pub struct LightReport {
    pub class: u8,
    pub id: u8,
    pub args: Vec<u8>,
    /// Transaction id override carried from the command spec (`None` = the device default).
    pub tx: Option<u8>,
    /// Explicit `data_size`. Legacy standard-matrix commands MUST send OpenRazer's fixed size or the
    /// firmware ACKs and never repaints; `None` derives it from the argument count (matrix).
    pub size: Option<u8>,
}

impl LightReport {
    /// The `data_size` byte that will be sent.
    #[must_use]
    pub fn data_size(&self) -> u8 {
        self.size
            .unwrap_or_else(|| self.args.len().min(ARGS_LEN) as u8)
    }

    /// The setter call the gate sends.
    #[must_use]
    pub(crate) fn to_call(&self) -> SetterCall<'_> {
        SetterCall {
            tx: self.tx,
            class: self.class,
            id: self.id,
            size: self.data_size(),
            args: &self.args,
        }
    }

    /// Does the report fit a report body and address a lighting class?
    #[must_use]
    pub fn is_valid(&self) -> bool {
        self.args.len() <= ARGS_LEN && LIGHTING_CLASSES.contains(&self.class)
    }
}

/// The report for the native static effect in `colour`; `None` when the device has no `static`
/// effect. `persist` flips the matrix varstore (arg 0) to onboard storage; the legacy dialect has no
/// storage, so `persist` is ignored there (callers refuse it first).
#[must_use]
pub fn static_report(l: &LightingDef, colour: Rgb, persist: bool) -> Option<LightReport> {
    let id = *l.effects.get("static")?;
    let (args, size) = match l.protocol {
        LightingProtocol::Matrix => {
            let mut args = l.effect.args.clone();
            args.push(id);
            // extended-matrix colour effects carry a `00 00 01` one-colour preamble, then RGB
            args.extend_from_slice(&[0x00, 0x00, 0x01, colour.r, colour.g, colour.b]);
            if persist {
                if let Some(varstore) = args.first_mut() {
                    *varstore = 0x01;
                }
            }
            (args, None)
        }
        LightingProtocol::Legacy => {
            // OpenRazer standard_matrix_effect_static: [STATIC, r, g, b], data_size 4. Any TOML
            // prefix (normally empty) is prepended verbatim.
            let mut args = l.effect.args.clone();
            args.extend_from_slice(&[id, colour.r, colour.g, colour.b]);
            (args, Some(0x04))
        }
    };
    Some(LightReport {
        class: l.effect.class,
        id: l.effect.id,
        args,
        tx: l.effect.transaction_id,
        size,
    })
}

/// The command that DISPLAYS a written custom frame.
#[must_use]
pub fn custom_display_report(l: &LightingDef) -> LightReport {
    let (args, size) = match l.protocol {
        // OpenRazer standard_matrix_effect_custom_frame: [CUSTOMFRAME, varstore], data_size 2.
        LightingProtocol::Legacy => (vec![l.custom_id, l.varstore], Some(0x02)),
        LightingProtocol::Matrix => {
            let mut a = l.effect.args.clone();
            a.push(l.custom_id);
            (a, None)
        }
    };
    LightReport {
        class: l.effect.class,
        id: l.effect.id,
        args,
        tx: l.effect.transaction_id,
        size,
    }
}

/// The custom-frame report for ONE row of a row-major `rows x cols` frame, or `None` when there is
/// nothing to paint (no `custom_frame` command, the row is past the frame, an empty span, or a row
/// that cannot fit a report body).
#[must_use]
pub fn row_report(l: &LightingDef, frame: &[Rgb], row: usize) -> Option<LightReport> {
    let cf = l.custom_frame.as_ref()?;
    if row >= usize::from(l.rows) {
        return None;
    }
    let cols = usize::from(l.cols);
    let start = row * cols;
    if start >= frame.len() || cols == 0 {
        return None;
    }
    let span = &frame[start..(start + cols).min(frame.len())];
    // Row layout (both eras): [<prefix>, row, start_col, stop_col, RGB..].
    let mut args = cf.args.clone();
    args.extend_from_slice(&[row as u8, 0, (span.len() - 1) as u8]);
    for c in span {
        args.extend_from_slice(&[c.r, c.g, c.b]);
    }
    if args.len() > ARGS_LEN {
        return None;
    }
    // LEGACY (0x03/0x0B) sends a FIXED data_size regardless of the painted span.
    let size = (l.protocol == LightingProtocol::Legacy).then_some(cf.size);
    Some(LightReport {
        class: cf.class,
        id: cf.id,
        args,
        tx: cf.transaction_id,
        size,
    })
}

/// Every row's report for a full-device frame.
#[must_use]
pub fn frame_reports(l: &LightingDef, frame: &[Rgb]) -> Vec<LightReport> {
    (0..usize::from(l.rows))
        .filter_map(|r| row_report(l, frame, r))
        .collect()
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::builtin_def;

    fn naga() -> LightingDef {
        builtin_def("naga").unwrap().lighting.unwrap()
    }

    fn widow() -> LightingDef {
        builtin_def("blackwidow").unwrap().lighting.unwrap()
    }

    const RED: Rgb = Rgb::new(255, 0, 0);

    #[test]
    fn matrix_static_is_byte_exact_and_persist_flips_the_varstore() {
        let r = static_report(&naga(), RED, false).unwrap();
        assert_eq!((r.class, r.id, r.tx, r.size), (0x0F, 0x02, None, None));
        assert_eq!(r.args, vec![0x00, 0x04, 0x01, 0x00, 0x00, 0x01, 0xFF, 0, 0]);
        assert_eq!(r.data_size(), 9);
        let p = static_report(&naga(), RED, true).unwrap();
        assert_eq!(p.args[0], 0x01);
        assert_eq!(&p.args[1..], &r.args[1..]);
    }

    #[test]
    fn legacy_static_uses_the_fixed_size_and_the_lighting_tx() {
        let r = static_report(&widow(), Rgb::new(1, 2, 3), false).unwrap();
        assert_eq!(
            (r.class, r.id, r.tx, r.size),
            (0x03, 0x0A, Some(0x3F), Some(4))
        );
        assert_eq!(r.args, vec![0x06, 1, 2, 3]);
        assert_eq!(r.data_size(), 4);
        assert_eq!(r.to_call().tx, Some(0x3F));
    }

    #[test]
    fn a_device_without_a_static_effect_has_no_static_report() {
        let mut l = naga();
        l.effects.remove("static");
        assert!(static_report(&l, RED, false).is_none());
    }

    #[test]
    fn display_reports() {
        let m = custom_display_report(&naga());
        assert_eq!((m.args.as_slice(), m.size), (&[0x00, 0x04, 0x08][..], None));
        let l = custom_display_report(&widow());
        assert_eq!(
            (l.args.as_slice(), l.size, l.tx),
            (&[0x05, 0x00][..], Some(2), Some(0x3F))
        );
    }

    #[test]
    fn matrix_rows_are_length_sized_and_legacy_rows_fixed() {
        let frame = vec![RED; 2];
        let rows = frame_reports(&naga(), &frame);
        assert_eq!(rows.len(), 1);
        assert_eq!(
            rows[0].args,
            vec![0x00, 0x04, 0, 0, 1, 255, 0, 0, 255, 0, 0]
        );
        assert_eq!((rows[0].size, rows[0].data_size()), (None, 11));

        let mut frame = vec![Rgb::BLACK; 132];
        frame[22 + 3] = Rgb::new(9, 8, 7);
        let rows = frame_reports(&widow(), &frame);
        assert_eq!(rows.len(), 6);
        let r1 = &rows[1];
        assert_eq!(
            (r1.class, r1.id, r1.size, r1.tx),
            (0x03, 0x0B, Some(0x46), Some(0x3F))
        );
        assert_eq!(
            &r1.args[..4],
            &[0xFF, 1, 0, 21],
            "frame id, row, first col, last col"
        );
        assert_eq!(
            &r1.args[4 + 9..4 + 12],
            &[9, 8, 7],
            "column 3 holds the lit key"
        );
        assert_eq!(r1.args.len(), 4 + 66);
    }

    #[test]
    fn degenerate_geometry_never_panics() {
        let mut l = widow();
        assert!(row_report(&l, &[], 0).is_none(), "empty frame");
        assert!(
            row_report(&l, &vec![RED; 132], 6).is_none(),
            "row past the matrix"
        );
        l.cols = 0;
        assert!(row_report(&l, &vec![RED; 132], 0).is_none(), "zero-width");
        l.cols = 40; // 4 + 120 bytes cannot fit a report
        assert!(row_report(&l, &vec![RED; 240], 0).is_none(), "oversize row");
        let mut m = naga();
        m.custom_frame = None;
        assert!(frame_reports(&m, &[RED, RED]).is_empty());
        // a short frame paints what it has
        let short = row_report(&widow(), &[RED; 5], 0).unwrap();
        assert_eq!(short.args[3], 4);
    }

    #[test]
    fn validity() {
        let r = static_report(&naga(), RED, false).unwrap();
        assert!(r.is_valid());
        assert!(
            !LightReport {
                class: 0x04,
                ..r.clone()
            }
            .is_valid(),
            "not a lighting class"
        );
        assert!(
            !LightReport {
                args: vec![0; 81],
                ..r
            }
            .is_valid()
        );
    }
}
