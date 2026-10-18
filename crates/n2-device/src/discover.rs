//! Registry-free capability discovery: enumerate every Razer `razer_report` control pipe, probe its
//! getter space (read-only), and classify each answer by its information structure. Two different
//! devices reveal two different feature suites from this one routine.

use crate::wire_exec::{PollPolicy, read_exec};
use crate::{RAZER_FEATURE_LEN, RAZER_VID};
use n2_transport::Transport;
use n2_wire::ARGS_LEN;
use std::collections::BTreeSet;

/// The transaction id the discovery sweep uses (getters ignore it; 0x1F matches the probes).
pub const PROBE_TX: u8 = 0x1F;

/// Send a READ and wait for the echoed success reply. `None` for any failure (silence, FAIL,
/// UNSUPPORTED, setter opcode).
#[must_use]
pub fn probe_read(
    t: &dyn Transport,
    policy: PollPolicy,
    tx: u8,
    class: u8,
    id: u8,
    size: u8,
    args: &[u8],
) -> Option<[u8; ARGS_LEN]> {
    read_exec(t, policy, tx, class, id, size, args).ok()
}

/// Classify a response by its information structure.
#[must_use]
pub fn classify(a: &[u8; ARGS_LEN]) -> &'static str {
    let p = &a[..20];
    let nz = p.iter().filter(|&&b| b != 0).count();
    if nz == 0 {
        return "empty";
    }
    let ascii = p.iter().filter(|&&b| (48..=122).contains(&b)).count();
    if ascii >= 5 && ascii + 1 >= nz {
        return "string";
    }
    if a[1] == a[3] && a[2] == a[4] && (a[1] | a[2]) != 0 {
        return "xy-pair";
    }
    if nz <= 2 {
        return "enum/level";
    }
    "struct/table"
}

/// Human hint for a command class.
#[must_use]
pub fn class_hint(c: u8) -> &'static str {
    match c {
        0x00 => "device-info",
        0x03 => "lighting (legacy)",
        0x04 => "sensitivity/dpi",
        0x06 => "onboard-storage",
        0x07 => "power/battery",
        0x0F => "lighting-matrix",
        _ => "?",
    }
}

/// One fingerprinted control pipe.
pub struct DeviceFp {
    pub vid: u16,
    pub pid: u16,
    pub usage_page: u16,
    pub usage: u16,
    pub classes: Vec<u8>,
    /// `(class, id, structure)` of every getter that answered with something.
    pub cmds: Vec<(u8, u8, &'static str)>,
}

/// Probe one control pipe's getter space (classes 0x00..=0x0F x ids 0x80..=0x8F, read-only).
pub fn fingerprint(t: &dyn Transport, tid: u8) -> (Vec<u8>, Vec<(u8, u8, &'static str)>) {
    fingerprint_with(t, PollPolicy::PROBE, tid)
}

/// [`fingerprint`] with an explicit reply-wait policy.
pub fn fingerprint_with(
    t: &dyn Transport,
    policy: PollPolicy,
    tid: u8,
) -> (Vec<u8>, Vec<(u8, u8, &'static str)>) {
    let mut cmds = Vec::new();
    let mut classes = BTreeSet::new();
    for class in 0x00u8..=0x0F {
        for id in 0x80u8..=0x8F {
            if let Some(a) = probe_read(t, policy, tid, class, id, 0x20, &[]) {
                let k = classify(&a);
                if k != "empty" {
                    cmds.push((class, id, k));
                    classes.insert(class);
                }
            }
        }
    }
    (classes.into_iter().collect(), cmds)
}

/// Discover and fingerprint every connected Razer `razer_report` pipe. Zero registry. An
/// enumeration failure or an unopenable pipe yields fewer results, never an error.
#[must_use]
pub fn discover() -> Vec<DeviceFp> {
    discover_with(PollPolicy::PROBE)
}

/// [`discover`] with an explicit reply-wait policy.
#[must_use]
pub fn discover_with(policy: PollPolicy) -> Vec<DeviceFp> {
    let Ok(infos) = n2_transport::enumerate() else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let mut seen = BTreeSet::new();
    for info in infos {
        if info.vid != RAZER_VID || info.feature_len != RAZER_FEATURE_LEN {
            continue;
        }
        if !seen.insert((info.pid, info.usage_page, info.usage)) {
            continue;
        }
        let Ok(t) = n2_transport::open_path(&info.path) else {
            continue;
        };
        let (classes, cmds) = fingerprint_with(&*t, policy, PROBE_TX);
        if !cmds.is_empty() {
            out.push(DeviceFp {
                vid: info.vid,
                pid: info.pid,
                usage_page: info.usage_page,
                usage: info.usage,
                classes,
                cmds,
            });
        }
    }
    out
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::testutil::FAST;
    use n2_testkit::MockDevice;
    use std::sync::Arc;

    fn args(prefix: &[u8]) -> [u8; ARGS_LEN] {
        let mut a = [0u8; ARGS_LEN];
        a[..prefix.len()].copy_from_slice(prefix);
        a
    }

    #[test]
    fn classifies_structures() {
        assert_eq!(classify(&args(&[])), "empty");
        assert_eq!(classify(&args(&[0x03])), "enum/level");
        assert_eq!(classify(&args(&[0x00, 0x45])), "enum/level");
        assert_eq!(classify(&args(&[0x00, 0x03, 0x20, 0x03, 0x20])), "xy-pair");
        assert_eq!(
            classify(&args(&[
                0x00, 0x64, 0x00, 0x01, 0xF0, 0x00, 0x00, 0x01, 0xE4
            ])),
            "struct/table"
        );
        assert_eq!(classify(&args(b"IO1735F09002641")), "string");
        assert_eq!(class_hint(0x04), "sensitivity/dpi");
        assert_eq!(class_hint(0x55), "?");
    }

    #[test]
    fn fingerprint_lists_only_answering_non_empty_getters() {
        let m = Arc::new(
            MockDevice::razer(0xA7, "n")
                .answering(0x04, 0x85, &[0, 3, 0x20, 3, 0x20])
                .answering(0x00, 0x84, &[3, 0])
                .answering(0x07, 0x80, &[]),
        );
        let (classes, cmds) = fingerprint_with(&m.handle(), FAST, 0x1F);
        assert_eq!(classes, vec![0x00, 0x04]);
        assert_eq!(
            cmds,
            vec![(0x00, 0x84, "enum/level"), (0x04, 0x85, "xy-pair")]
        );
        assert!(
            m.asked().iter().all(|&(_, id)| id >= 0x80),
            "a sweep sends getters only"
        );
    }

    #[test]
    fn a_short_success_read_never_counts() {
        let m = Arc::new(MockDevice::razer(1, "n").answering(0x04, 0x85, &[0, 3]));
        m.inject(n2_testkit::Fault::ShortRead(9));
        let tight = PollPolicy {
            interval: std::time::Duration::from_millis(1),
            polls: 5,
            rearm_every: 0,
        };
        assert!(probe_read(&m.handle(), tight, 0x1F, 4, 0x85, 2, &[]).is_none());
    }

    #[test]
    fn probe_read_refuses_setters() {
        let m = Arc::new(MockDevice::razer(1, "n").answering(0x04, 0x05, &[1]));
        assert!(probe_read(&m.handle(), FAST, 0x1F, 4, 0x05, 2, &[]).is_none());
        assert!(m.asked().is_empty());
    }

    #[test]
    fn discover_walks_the_bus_and_dedupes_collections() {
        let _l = n2_testkit::lock();
        let a = Arc::new(MockDevice::razer(0xA7, "n").answering(0x00, 0x84, &[3, 0]));
        let silent = Arc::new(MockDevice::razer(0xB0, "mute"));
        let _g = n2_testkit::bus(&[a, silent]);
        let found = discover_with(FAST);
        assert_eq!(found.len(), 1, "the mute pipe answers nothing");
        assert_eq!((found[0].pid, found[0].classes.clone()), (0xA7, vec![0x00]));
    }
}
