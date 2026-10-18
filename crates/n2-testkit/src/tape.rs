//! Tapes: recorded feature-report conversations.
//!
//! A [`Tape`] is an ordered list of [`Event`]s - the buffers sent with `set_feature` and the
//! buffers returned by `get_feature`. [`Recorder`] wraps any [`Transport`] and captures a tape;
//! [`TapePlayer`] replays one as a transport, FAILING on the first divergence (a request that does
//! not match the recording byte for byte) so a test pins the exact wire behaviour of the code
//! under test against recorded reality.
//!
//! Text form, one event per line, `#` starts a comment:
//! ```text
//! # n2 tape v1
//! > 00001f00000... (hex of a set_feature buffer)
//! < 00021f00000... (hex of a get_feature reply)
//! ```

use anyhow::{Result, anyhow, bail};
use n2_transport::{Transport, WireLock};
use std::collections::VecDeque;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// One wire event.
#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    /// A buffer sent to the device with `set_feature`.
    Set(Vec<u8>),
    /// A buffer the device returned from `get_feature`.
    Get(Vec<u8>),
}

/// An ordered recording.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Tape {
    pub events: Vec<Event>,
}

fn hex(b: &[u8]) -> String {
    use std::fmt::Write;
    b.iter().fold(String::new(), |mut s, x| {
        let _ = write!(s, "{x:02x}");
        s
    })
}

fn unhex(s: &str) -> Result<Vec<u8>> {
    if s.len() % 2 != 0 || !s.is_ascii() {
        bail!("bad hex string (odd length or non-ascii): {s:?}");
    }
    (0..s.len())
        .step_by(2)
        .map(|i| {
            u8::from_str_radix(&s[i..i + 2], 16)
                .map_err(|e| anyhow!("bad hex {:?}: {e}", &s[i..i + 2]))
        })
        .collect()
}

impl Tape {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Append an event (builder style).
    #[must_use]
    pub fn with(mut self, e: Event) -> Self {
        self.events.push(e);
        self
    }

    /// Serialize to the text form.
    #[must_use]
    pub fn to_text(&self) -> String {
        let mut out = String::from("# n2 tape v1\n");
        for e in &self.events {
            match e {
                Event::Set(b) => out.push_str(
                    &[
                        "> ",
                        &hex(b),
                        "
",
                    ]
                    .concat(),
                ),
                Event::Get(b) => out.push_str(
                    &[
                        "< ",
                        &hex(b),
                        "
",
                    ]
                    .concat(),
                ),
            }
        }
        out
    }

    /// Parse the text form.
    pub fn parse(text: &str) -> Result<Tape> {
        let mut tape = Tape::new();
        for (n, line) in text.lines().enumerate() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let ctx = |e: anyhow::Error| e.context(format!("tape line {}", n + 1));
            if let Some(h) = line.strip_prefix('>') {
                tape.events.push(Event::Set(unhex(h.trim()).map_err(ctx)?));
            } else if let Some(h) = line.strip_prefix('<') {
                tape.events.push(Event::Get(unhex(h.trim()).map_err(ctx)?));
            } else {
                bail!("tape line {}: expected '>' or '<', got {line:?}", n + 1);
            }
        }
        Ok(tape)
    }
}

/// Wraps a transport and records everything that crosses it.
pub struct Recorder<T: Transport> {
    inner: T,
    tape: Mutex<Tape>,
}

impl<T: Transport> Recorder<T> {
    pub fn new(inner: T) -> Self {
        Recorder {
            inner,
            tape: Mutex::new(Tape::new()),
        }
    }

    /// The tape recorded so far.
    pub fn tape(&self) -> Tape {
        lock(&self.tape).clone()
    }
}

impl<T: Transport> Transport for Recorder<T> {
    fn set_feature(&self, buf: &[u8]) -> Result<()> {
        lock(&self.tape).events.push(Event::Set(buf.to_vec()));
        self.inner.set_feature(buf)
    }

    fn get_feature(&self, buf: &mut [u8]) -> Result<usize> {
        let n = self.inner.get_feature(buf)?;
        lock(&self.tape).events.push(Event::Get(buf[..n].to_vec()));
        Ok(n)
    }

    fn wire_lock(&self) -> Option<Arc<WireLock>> {
        self.inner.wire_lock()
    }
}

/// Replays a [`Tape`] as a transport, strictly in order.
pub struct TapePlayer {
    remaining: Mutex<VecDeque<Event>>,
    wire: Arc<WireLock>,
}

impl TapePlayer {
    #[must_use]
    pub fn new(tape: Tape) -> Self {
        TapePlayer {
            remaining: Mutex::new(tape.events.into()),
            wire: Arc::new(WireLock::new_local()),
        }
    }

    /// Events not yet consumed.
    pub fn remaining(&self) -> usize {
        lock(&self.remaining).len()
    }

    /// True once the whole recording was consumed.
    pub fn finished(&self) -> bool {
        self.remaining() == 0
    }
}

impl Transport for TapePlayer {
    fn set_feature(&self, buf: &[u8]) -> Result<()> {
        let mut q = lock(&self.remaining);
        match q.pop_front() {
            Some(Event::Set(want)) if want == buf => Ok(()),
            Some(Event::Set(want)) => {
                bail!(
                    "tape divergence: sent {} but the recording has {}",
                    hex(buf),
                    hex(&want)
                )
            }
            Some(Event::Get(_)) => {
                bail!("tape divergence: sent a request where the recording expects a read")
            }
            None => bail!("tape exhausted: unexpected request {}", hex(buf)),
        }
    }

    fn get_feature(&self, buf: &mut [u8]) -> Result<usize> {
        let mut q = lock(&self.remaining);
        match q.pop_front() {
            Some(Event::Get(reply)) => {
                let n = reply.len().min(buf.len());
                buf[..n].copy_from_slice(&reply[..n]);
                Ok(n)
            }
            Some(Event::Set(_)) => {
                bail!("tape divergence: read where the recording expects a request")
            }
            None => bail!("tape exhausted: unexpected read"),
        }
    }

    fn wire_lock(&self) -> Option<Arc<WireLock>> {
        Some(self.wire.clone())
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::{MockDevice, Rng};
    use n2_wire::{BUF_LEN, Report};

    fn exchange(t: &dyn Transport, class: u8, id: u8) -> Vec<u8> {
        t.set_feature(&Report::command(0x1F, class, id, 2).to_buf())
            .unwrap();
        let mut out = [0u8; BUF_LEN];
        let n = t.get_feature(&mut out).unwrap();
        out[..n].to_vec()
    }

    #[test]
    fn record_serialize_parse_and_replay_round_trip() {
        let dev = Arc::new(MockDevice::razer(0xA7, "P").answering(0, 0x81, &[1, 2]));
        let rec = Recorder::new(dev.handle());
        let live = exchange(&rec, 0, 0x81);
        let tape = rec.tape();
        assert_eq!(tape.events.len(), 2);

        let parsed = Tape::parse(&tape.to_text()).unwrap();
        assert_eq!(parsed, tape);

        let player = TapePlayer::new(parsed);
        let replayed = exchange(&player, 0, 0x81);
        assert_eq!(replayed, live, "replay returns the recorded reply");
        assert!(player.finished());
    }

    #[test]
    fn divergence_and_exhaustion_are_errors() {
        let tape = Tape::new()
            .with(Event::Set(vec![1, 2, 3]))
            .with(Event::Get(vec![9]));
        let p = TapePlayer::new(tape.clone());
        let err = p.set_feature(&[1, 2, 4]).err().unwrap().to_string();
        assert!(err.contains("divergence"), "{err}");
        let p = TapePlayer::new(tape.clone());
        assert!(
            p.get_feature(&mut [0u8; 4]).is_err(),
            "read before the recorded request"
        );
        let p = TapePlayer::new(tape);
        p.set_feature(&[1, 2, 3]).unwrap();
        let mut b = [0u8; 4];
        assert_eq!(p.get_feature(&mut b).unwrap(), 1);
        assert!(
            p.set_feature(&[1])
                .err()
                .unwrap()
                .to_string()
                .contains("exhausted")
        );
        assert!(p.get_feature(&mut b).is_err());
    }

    #[test]
    fn parser_accepts_comments_and_rejects_garbage() {
        let t = Tape::parse("# hi\n\n> 0a0b\n  < ff \n").unwrap();
        assert_eq!(
            t.events,
            vec![Event::Set(vec![0x0a, 0x0b]), Event::Get(vec![0xff])]
        );
        for bad in ["> 0", "> zz", "? 00", "<", "> 0é"] {
            let e = Tape::parse(bad);
            if bad == "<" {
                assert_eq!(
                    e.unwrap().events,
                    vec![Event::Get(vec![])],
                    "empty payload is legal"
                );
            } else {
                assert!(e.is_err(), "{bad:?} should fail");
            }
        }
        assert!(
            Tape::parse("> 0")
                .err()
                .unwrap()
                .to_string()
                .contains("line 1")
        );
    }

    #[test]
    fn random_tapes_round_trip_through_text() {
        let mut rng = Rng::new(0xBEEF);
        for _ in 0..50 {
            let mut t = Tape::new();
            for _ in 0..rng.range(0, 8) {
                let len = rng.range(0, 100) as usize;
                let b = rng.bytes(len);
                t = t.with(if rng.chance(1, 2) {
                    Event::Set(b)
                } else {
                    Event::Get(b)
                });
            }
            assert_eq!(Tape::parse(&t.to_text()).unwrap(), t);
        }
    }
}
