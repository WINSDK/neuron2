#![forbid(unsafe_code)]

//! The Razer vendor wire format: the 90-byte `razer_report`, its CRC, and status codes, plus the
//! protocol ledger of known opcodes lives in `n2_data::ledger`.
//!
//! Framing (verified live): a HID *feature report* of 91 bytes = 1 report-id byte (0x00)
//! followed by the 90-byte report. CRC = XOR of report bytes [2..=87], i.e. buffer
//! bytes [3..=88], stored at buffer[89]. Reserved trailing byte = 0.

pub mod hex;

/// Length of the on-wire report (excludes the leading HID report-id byte).
pub const REPORT_LEN: usize = 90;
/// Full HID feature buffer length (report-id byte + report).
pub const BUF_LEN: usize = REPORT_LEN + 1;
/// Length of the argument payload.
pub const ARGS_LEN: usize = 80;

/// Device-side processing status returned in the reply.
#[derive(Debug, PartialEq)]
pub enum Status {
    New,
    Busy,
    Success,
    Fail,
    Timeout,
    Unsupported,
    Other(u8),
}

impl Status {
    #[must_use]
    pub fn from_u8(v: u8) -> Self {
        match v {
            0 => Status::New,
            1 => Status::Busy,
            2 => Status::Success,
            3 => Status::Fail,
            4 => Status::Timeout,
            5 => Status::Unsupported,
            o => Status::Other(o),
        }
    }
}

/// A decoded Razer report. The argument payload is the 80-byte body.
#[derive(Debug, PartialEq)]
pub struct Report {
    pub status: u8,
    pub transaction_id: u8,
    pub data_size: u8,
    pub class: u8,
    pub id: u8,
    pub args: [u8; ARGS_LEN],
}

impl Report {
    /// Build an outgoing command (status 0, no remaining packets, zero args).
    #[must_use]
    pub fn command(transaction_id: u8, class: u8, id: u8, size: u8) -> Self {
        Report {
            status: 0,
            transaction_id,
            data_size: size,
            class,
            id,
            args: [0; ARGS_LEN],
        }
    }

    /// Build a command with its argument bytes (truncated to 80).
    #[must_use]
    pub fn with_args(transaction_id: u8, class: u8, id: u8, size: u8, args: &[u8]) -> Self {
        let mut r = Report::command(transaction_id, class, id, size);
        let n = args.len().min(ARGS_LEN);
        r.args[..n].copy_from_slice(&args[..n]);
        r
    }

    /// Serialize into the 91-byte HID feature buffer (with report-id and CRC).
    #[must_use]
    pub fn to_buf(&self) -> [u8; BUF_LEN] {
        let mut b = [0u8; BUF_LEN];
        b[1] = self.status;
        b[2] = self.transaction_id;
        // b[3..=4] remaining_packets = 0; b[5] protocol_type = 0
        b[6] = self.data_size;
        b[7] = self.class;
        b[8] = self.id;
        b[9..89].copy_from_slice(&self.args);
        b[89] = crc(&b);
        b
    }

    /// Parse a 91-byte reply buffer.
    #[must_use]
    pub fn from_buf(b: &[u8; BUF_LEN]) -> Self {
        let mut args = [0u8; ARGS_LEN];
        args.copy_from_slice(&b[9..89]);
        Report {
            status: b[1],
            transaction_id: b[2],
            data_size: b[6],
            class: b[7],
            id: b[8],
            args,
        }
    }

    #[must_use]
    pub fn status(&self) -> Status {
        Status::from_u8(self.status)
    }
}

/// Razer CRC: XOR of buffer bytes [3..=88].
#[must_use]
pub fn crc(buf: &[u8; BUF_LEN]) -> u8 {
    buf[3..=88].iter().fold(0u8, |c, &b| c ^ b)
}

/// Read one reply frame's status IF it echoes the awaited command (`b[7]==class && b[8]==id`,
/// status from `b[1]`). `None` means the buffer is not (yet) our reply (cross-talk): keep
/// polling. Takes a slice; a buffer too short to hold offsets 1/7/8 is `None`, never a panic.
#[must_use]
pub fn reply_status(b: &[u8], class: u8, id: u8) -> Option<Status> {
    if b.len() <= 8 {
        return None;
    }
    (b[7] == class && b[8] == id).then(|| Status::from_u8(b[1]))
}

/// Validate a complete `razer_report` reply (report id, transaction, size, CRC, reserved byte)
/// before its status or payload can affect the caller.
#[must_use]
pub fn razer_reply_status(
    b: &[u8; BUF_LEN],
    transaction_id: u8,
    class: u8,
    id: u8,
) -> Option<Status> {
    if b[0] != 0
        || b[2] != transaction_id
        || usize::from(b[6]) > ARGS_LEN
        || b[90] != 0
        || b[89] != crc(b)
    {
        return None;
    }
    reply_status(b, class, id)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    /// xorshift32 for deterministic property-style sweeps (no external RNG).
    fn xs(state: &mut u32) -> u32 {
        let mut x = *state;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        *state = x;
        x
    }

    fn random_report(s: &mut u32) -> Report {
        let mut args = [0u8; ARGS_LEN];
        for a in &mut args {
            *a = xs(s) as u8;
        }
        Report {
            status: xs(s) as u8,
            transaction_id: xs(s) as u8,
            data_size: xs(s) as u8,
            class: xs(s) as u8,
            id: xs(s) as u8,
            args,
        }
    }

    #[test]
    fn roundtrip_and_crc() {
        let r = Report::command(0x1F, 0x00, 0x81, 0x02);
        let buf = r.to_buf();
        assert_eq!(buf[0], 0x00);
        assert_eq!(buf[2], 0x1F);
        assert_eq!(buf[6], 0x02);
        assert_eq!(buf[8], 0x81);
        assert_eq!(buf[89], 0x02 ^ 0x81);
        let back = Report::from_buf(&buf);
        assert_eq!((back.class, back.id, back.data_size), (0x00, 0x81, 0x02));
    }

    #[test]
    fn reply_status_is_the_echo_filter() {
        let mut b = Report::command(0x1F, 0x04, 0x85, 0x07).to_buf();
        b[1] = 0x02;
        assert_eq!(reply_status(&b, 0x04, 0x85), Some(Status::Success));
        b[1] = 0x03;
        assert_eq!(reply_status(&b, 0x04, 0x85), Some(Status::Fail));
        assert_eq!(reply_status(&b, 0x04, 0x86), None, "id mismatch");
        assert_eq!(reply_status(&b, 0x00, 0x85), None, "class mismatch");
        assert_eq!(reply_status(&b[..8], 0x04, 0x85), None, "too short");
        assert_eq!(reply_status(&[], 0x04, 0x85), None, "empty");
    }

    #[test]
    fn razer_reply_rejects_wrong_transaction_or_damaged_frame() {
        let mut b = Report::command(0x1F, 0x04, 0x85, 0x02).to_buf();
        b[1] = 2;
        assert_eq!(
            razer_reply_status(&b, 0x1F, 0x04, 0x85),
            Some(Status::Success)
        );
        assert_eq!(razer_reply_status(&b, 0x3F, 0x04, 0x85), None);
        b[9] = 0x12;
        assert_eq!(
            razer_reply_status(&b, 0x1F, 0x04, 0x85),
            None,
            "bad payload CRC"
        );
        b[89] = crc(&b);
        b[90] = 1;
        assert_eq!(
            razer_reply_status(&b, 0x1F, 0x04, 0x85),
            None,
            "reserved byte"
        );
        b[90] = 0;
        b[0] = 1;
        b[89] = crc(&b);
        assert_eq!(razer_reply_status(&b, 0x1F, 0x04, 0x85), None, "report id");
        b[0] = 0;
        b[6] = 81;
        b[89] = crc(&b);
        assert_eq!(
            razer_reply_status(&b, 0x1F, 0x04, 0x85),
            None,
            "oversize data_size"
        );
    }

    #[test]
    fn with_args_places_and_truncates() {
        let r = Report::with_args(1, 2, 3, 4, &[9, 8, 7]);
        assert_eq!(&r.args[..4], &[9, 8, 7, 0]);
        let long = [5u8; 100];
        let r = Report::with_args(1, 2, 3, 4, &long);
        assert_eq!(r.args, [5u8; ARGS_LEN]);
    }

    #[test]
    fn status_from_u8_maps_every_known_code() {
        let known = [
            Status::New,
            Status::Busy,
            Status::Success,
            Status::Fail,
            Status::Timeout,
            Status::Unsupported,
        ];
        for (i, s) in known.iter().enumerate() {
            assert_eq!(Status::from_u8(i as u8), *s);
        }
        assert_eq!(Status::from_u8(6), Status::Other(6));
        assert_eq!(Status::from_u8(255), Status::Other(255));
    }

    #[test]
    fn sweep_roundtrip_and_single_byte_crc_sensitivity() {
        let mut s = 0x1234_5678u32;
        for _ in 0..300 {
            let r = random_report(&mut s);
            let buf = r.to_buf();
            assert_eq!(Report::from_buf(&buf), r);
            let original = crc(&buf);
            assert_eq!(original, buf[89]);
            let idx = 3 + (xs(&mut s) as usize % 86);
            let delta = 1 + (xs(&mut s) % 255) as u8;
            let mut c = buf;
            c[idx] ^= delta;
            assert_ne!(crc(&c), original, "byte {idx} is in the CRC span");
            let outside = [0usize, 1, 2, 89, 90][xs(&mut s) as usize % 5];
            let mut c = buf;
            c[outside] ^= delta;
            assert_eq!(crc(&c), original, "byte {outside} is outside the span");
        }
    }

    #[test]
    fn reply_status_never_panics_on_short_slices() {
        let mut s = 99u32;
        for len in 0..96usize {
            let v: Vec<u8> = (0..len).map(|_| xs(&mut s) as u8).collect();
            let r = reply_status(&v, xs(&mut s) as u8, xs(&mut s) as u8);
            if len <= 8 {
                assert_eq!(r, None);
            }
        }
    }

    #[test]
    fn every_ledger_opcode_fits_the_report_body() {
        for o in n2_data::ledger::ALL {
            assert!(usize::from(o.size) <= ARGS_LEN, "{}", o.name);
        }
    }
}
