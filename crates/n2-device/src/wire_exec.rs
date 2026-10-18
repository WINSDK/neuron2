//! The one request/reply conversation loop for the `razer_report` protocol.
//!
//! Everything that talks to a control pipe (the [`crate::Device`] handle, the probe sweep and the
//! autoprobe) goes through [`converse`], so the framing, echo filter, reply validation and wire-lock
//! discipline exist exactly once. It is deliberately policy-free: whether a setter opcode may be
//! sent is decided by the callers ([`crate::Device::exec_dynamic_tx`] refuses them,
//! `Device::exec_setter` admits only gate-known ones).

use anyhow::{Result, bail};
use n2_transport::Transport;
use n2_wire::{ARGS_LEN, BUF_LEN, Report, Status, razer_reply_status};
use std::time::Duration;

/// How patiently a conversation waits for the device to echo a reply.
#[derive(Clone, Copy)]
pub struct PollPolicy {
    /// Sleep before each GetFeature poll.
    pub interval: Duration,
    /// Number of polls before the conversation times out.
    pub polls: u32,
    /// Re-send the request every this many polls (a busy or slow wireless link may have dropped it).
    pub rearm_every: u32,
}

impl PollPolicy {
    /// The control-path default: 60 polls x 10 ms, re-armed every 12th poll (hardware-proven).
    pub const DEFAULT: PollPolicy = PollPolicy {
        interval: Duration::from_millis(10),
        polls: 60,
        rearm_every: 12,
    };

    /// A finer-grained, shorter policy for the discovery sweep.
    pub const PROBE: PollPolicy = PollPolicy {
        interval: Duration::from_millis(8),
        polls: 40,
        rearm_every: 12,
    };

    /// For tests against a phantom: 1 ms grain so mock conversations do not pay the hardware
    /// wait, still long enough (24 polls, re-armed at 12) to exercise a re-arm.
    pub const TEST: PollPolicy = PollPolicy {
        interval: Duration::from_millis(1),
        polls: 24,
        rearm_every: 12,
    };

    /// 2 ms grain for latency measurement during synthesis, `polls` polls long.
    #[must_use]
    pub const fn fine(polls: u32) -> PollPolicy {
        PollPolicy {
            interval: Duration::from_millis(2),
            polls,
            rearm_every: 48,
        }
    }
}

impl Default for PollPolicy {
    fn default() -> Self {
        PollPolicy::DEFAULT
    }
}

/// Is `(class, id)` a setter? Razer getters have the id's high bit set; every setter has it clear.
#[must_use]
pub const fn is_setter(_class: u8, id: u8) -> bool {
    id & 0x80 == 0
}

/// Build the outgoing 91-byte feature buffer. Refuses arguments that do not fit the 80-byte body
/// rather than silently truncating them.
pub(crate) fn frame(tx: u8, class: u8, id: u8, size: u8, args: &[u8]) -> Result<[u8; BUF_LEN]> {
    if args.len() > ARGS_LEN {
        bail!(
            "{} argument bytes do not fit the {ARGS_LEN}-byte report body",
            args.len()
        );
    }
    if usize::from(size) > ARGS_LEN {
        bail!("data size {size} exceeds the {ARGS_LEN}-byte report body");
    }
    Ok(Report::with_args(tx, class, id, size, args).to_buf())
}

/// Send one command and poll for its echoed reply. Holds the pipe's wire lock for the WHOLE
/// conversation (set -> poll [-> re-arm]); pair atomicity is the unit.
///
/// A reply counts only if it is a whole 91-byte frame that `razer_reply_status` validates (report
/// id, transaction id, size, CRC, reserved byte) AND echoes `(class, id)`. A short or damaged frame
/// is treated as silence. Returns the 80-byte reply body on SUCCESS.
pub(crate) fn converse(
    t: &dyn Transport,
    policy: PollPolicy,
    tx: u8,
    class: u8,
    id: u8,
    size: u8,
    args: &[u8],
) -> Result<[u8; ARGS_LEN]> {
    let out = frame(tx, class, id, size, args)?;
    let wire = t.wire_lock();
    let _wire = wire.as_ref().map(|w| w.acquire());
    t.set_feature(&out)?;
    for i in 0..policy.polls {
        std::thread::sleep(policy.interval);
        let mut b = [0u8; BUF_LEN];
        if t.get_feature(&mut b).is_ok_and(|n| n >= BUF_LEN) {
            if let Some(status) = razer_reply_status(&b, tx, class, id) {
                match status {
                    Status::Success => return Ok(Report::from_buf(&b).args),
                    Status::Fail => {
                        bail!("device reported FAIL for command {class:#04x}/{id:#04x}")
                    }
                    Status::Unsupported => bail!("command {class:#04x}/{id:#04x} unsupported"),
                    Status::New | Status::Busy | Status::Timeout | Status::Other(_) => {}
                }
            }
        }
        if policy.rearm_every > 0 && i % policy.rearm_every == policy.rearm_every - 1 {
            t.set_feature(&out)?;
        }
    }
    bail!("timed out waiting for reply to {class:#04x}/{id:#04x}")
}

/// A read: [`converse`] after refusing setter opcodes. The entry point for probes and typed reads.
pub(crate) fn read_exec(
    t: &dyn Transport,
    policy: PollPolicy,
    tx: u8,
    class: u8,
    id: u8,
    size: u8,
    args: &[u8],
) -> Result<[u8; ARGS_LEN]> {
    if is_setter(class, id) {
        bail!("{class:#04x}/{id:#04x} is a setter opcode; setters go through the WriteGate");
    }
    converse(t, policy, tx, class, id, size, args)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use n2_testkit::{Fault, MockDevice};
    use std::sync::Arc;

    fn dev() -> Arc<MockDevice> {
        Arc::new(MockDevice::razer(0xA7, "x").answering(4, 0x85, &[0, 3, 0x20, 3, 0x20]))
    }

    #[test]
    fn setter_rule_is_the_high_bit() {
        assert!(is_setter(4, 0x05));
        assert!(!is_setter(4, 0x85));
        assert!(is_setter(0, 0x04));
    }

    #[test]
    fn frame_refuses_oversize_instead_of_truncating() {
        assert!(frame(1, 4, 0x85, 7, &[0; 81]).is_err());
        assert!(frame(1, 4, 0x85, 81, &[]).is_err());
        let f = frame(0x1F, 4, 0x85, 7, &[9]).unwrap();
        assert_eq!((f[2], f[7], f[8], f[9]), (0x1F, 4, 0x85, 9));
    }

    #[test]
    fn success_returns_the_body_and_unsupported_is_an_error() {
        let d = dev();
        let h = d.handle();
        let a = converse(&h, PollPolicy::TEST, 0x1F, 4, 0x85, 7, &[]).unwrap();
        assert_eq!(&a[..5], &[0, 3, 0x20, 3, 0x20]);
        let e = converse(&h, PollPolicy::TEST, 0x1F, 9, 0x99, 1, &[]).unwrap_err();
        assert!(e.to_string().contains("unsupported"), "{e}");
    }

    #[test]
    fn read_exec_refuses_a_setter_without_touching_the_wire() {
        let d = dev();
        let h = d.handle();
        let e = read_exec(&h, PollPolicy::TEST, 0x1F, 4, 0x05, 7, &[]).unwrap_err();
        assert!(e.to_string().contains("WriteGate"), "{e}");
        assert!(d.asked().is_empty());
    }

    #[test]
    fn silence_times_out_without_rearm_and_recovers_with_it() {
        let no_rearm = PollPolicy {
            interval: Duration::from_millis(1),
            polls: 6,
            rearm_every: 0,
        };
        let d = dev();
        d.inject(Fault::Silence);
        let e = converse(&d.handle(), no_rearm, 0x1F, 4, 0x85, 7, &[]).unwrap_err();
        assert!(e.to_string().contains("timed out"), "{e}");
        assert_eq!(d.asked().len(), 1);
        // The re-arm at poll 12 re-sends the request; the silence was one-shot, so it is answered.
        let d = dev();
        d.inject(Fault::Silence);
        let a = converse(&d.handle(), PollPolicy::TEST, 0x1F, 4, 0x85, 7, &[]).unwrap();
        assert_eq!(a[1], 3);
        assert_eq!(d.asked().len(), 2);
    }

    #[test]
    fn crosstalk_crc_and_short_replies_are_not_accepted_as_our_reply() {
        for fault in [Fault::CrossTalk, Fault::CrcCorrupt, Fault::ShortRead(20)] {
            let d = dev();
            d.inject(fault.clone());
            let r = converse(&d.handle(), PollPolicy::TEST, 0x1F, 4, 0x85, 7, &[]);
            // The one faulted conversation consumes the fault on the first send; the re-arm at
            // poll 12 then gets a clean answer, so a damaged first reply must never be returned.
            let a = r.unwrap();
            assert_eq!(&a[..5], &[0, 3, 0x20, 3, 0x20], "{fault:?}");
            assert!(
                d.asked().len() >= 2,
                "{fault:?}: the damaged reply was skipped, not accepted"
            );
        }
    }

    #[test]
    fn transport_errors_propagate() {
        let d = dev();
        d.inject(Fault::Blip);
        assert!(converse(&d.handle(), PollPolicy::TEST, 0x1F, 4, 0x85, 7, &[]).is_err());
    }
}
