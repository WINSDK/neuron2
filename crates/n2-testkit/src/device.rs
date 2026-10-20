//! A scriptable `razer_report` phantom with fault injection.
//!
//! A status byte is not evidence: real firmware has been observed answering SUCCESS with an
//! all-zero body for hundreds of unknown opcodes. [`MockDevice::parroting`] reproduces that, so
//! validators can be written against it. Phantoms test MECHANISM (failure modes, framing, state
//! machines); for the vocabulary of a real board assert against a curated device definition, never against
//! a table the code under test also reads.

use anyhow::{Result, bail};
use n2_transport::mock::Phantom;
use n2_transport::{DevicePath, HidDeviceInfo, Transport, WireLock};
use n2_wire::{ARGS_LEN, BUF_LEN, Report, crc};
use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// How the phantom answers one `(class, id)` request.
#[derive(Clone)]
pub enum Answer {
    /// SUCCESS carrying this body (zero-padded to 80 bytes).
    Success(Vec<u8>),
    /// A non-SUCCESS status byte (1 busy, 3 fail, 4 timeout, 5 unsupported).
    Status(u8),
    /// SUCCESS with an all-zero body: the parrot.
    Echo,
}

/// A firmware misbehaviour, consumed one per conversation from the fault queue.
#[derive(Debug, Clone, PartialEq)]
pub enum Fault {
    /// The request is accepted but no reply echoes it (drives a poll loop to its timeout).
    Silence,
    /// The reply echoes a DIFFERENT `(class, id)`: another conversation answer cross-read.
    CrossTalk,
    /// The reply carries this body instead of the scripted one.
    Garbage(Vec<u8>),
    /// A structurally valid reply with a corrupted CRC byte.
    CrcCorrupt,
    /// `get_feature` fills only the first `n` bytes and reports `n`.
    ShortRead(usize),
    /// This call and every later one error: unplugged mid-conversation.
    Yank,
    /// This one call errors; normal service resumes after it.
    Blip,
    /// No fault: this conversation is served normally. Queue it to aim a later fault at the Nth
    /// conversation.
    Pass,
}

struct Pending {
    frame: [u8; BUF_LEN],
    /// 0 = deliver in full.
    truncate: usize,
}

/// The shared state of one phantom device.
pub struct MockDevice {
    info: HidDeviceInfo,
    answers: HashMap<(u8, u8), Answer>,
    parrot: bool,
    /// setter `(class, id)` -> getter `(class, id)`: a setter stores its args for the getter.
    pairs: HashMap<(u8, u8), (u8, u8)>,
    /// getter `(class, id)` -> how many leading argument bytes select its register (0 = one
    /// register for the getter; 1 = per plane; 3 = per `[profile, button, shift]`, ...).
    keys: HashMap<(u8, u8), usize>,
    /// `(getter, key bytes)` -> stored reply body.
    registers: Mutex<HashMap<((u8, u8), Vec<u8>), Vec<u8>>>,
    faults: Mutex<VecDeque<Fault>>,
    log: Mutex<Vec<Vec<u8>>>,
    pending: Mutex<Option<Pending>>,
    yanked: AtomicBool,
    wire: Arc<WireLock>,
}

impl MockDevice {
    /// A phantom shaped like a Razer control pipe: VID 0x1532, 91-byte feature report.
    #[must_use]
    pub fn razer(pid: u16, product: &str) -> Self {
        Self::new(HidDeviceInfo {
            vid: 0x1532,
            pid,
            usage_page: 0x0001,
            usage: 0x0002,
            feature_len: BUF_LEN as u16,
            input_len: 0,
            output_len: 0,
            path: DevicePath::from_native(&format!(
                "\\\\?\\hid#vid_1532&pid_{pid:04x}&mi_00#phantom"
            )),
            product: product.to_string(),
        })
    }

    /// A phantom with a caller-built enumeration record.
    #[must_use]
    pub fn new(info: HidDeviceInfo) -> Self {
        MockDevice {
            info,
            answers: HashMap::new(),
            parrot: false,
            pairs: HashMap::new(),
            keys: HashMap::new(),
            registers: Mutex::new(HashMap::new()),
            faults: Mutex::new(VecDeque::new()),
            log: Mutex::new(Vec::new()),
            pending: Mutex::new(None),
            yanked: AtomicBool::new(false),
            wire: Arc::new(WireLock::new_local()),
        }
    }

    /// This `(class, id)` answers SUCCESS carrying `args`.
    #[must_use]
    pub fn answering(mut self, class: u8, id: u8, args: &[u8]) -> Self {
        self.answers
            .insert((class, id), Answer::Success(args.to_vec()));
        self
    }

    /// This `(class, id)` answers with a non-SUCCESS status (UNSUPPORTED elsewhere by default).
    #[must_use]
    pub fn refusing(mut self, class: u8, id: u8, status: u8) -> Self {
        self.answers.insert((class, id), Answer::Status(status));
        self
    }

    /// Answer SUCCESS-with-empty-body to every otherwise-unknown header.
    #[must_use]
    pub fn parroting(mut self) -> Self {
        self.parrot = true;
        self
    }

    /// A setter/getter pair: the setter answers SUCCESS and stores its args; the getter then
    /// returns the stored bytes (seed with [`MockDevice::answering`] for the initial value).
    /// This is what a read-back verify needs to see a write land.
    #[must_use]
    pub fn stateful(self, set: (u8, u8), get: (u8, u8)) -> Self {
        self.stateful_keyed(set, get, 0)
    }

    /// [`MockDevice::stateful`] with one register per value of the first `key_len` argument
    /// bytes, the way the firmware keeps them: a setter's leading args (`[varstore, ..]`,
    /// `[profile, button, shift, ..]`) select the register it writes, and a getter's leading
    /// args select the register it reads. A write to one plane or button is then invisible to
    /// the others. Unwritten registers fall back to the [`MockDevice::answering`] seed (or a
    /// [`MockDevice::seeding`] one).
    #[must_use]
    pub fn stateful_keyed(mut self, set: (u8, u8), get: (u8, u8), key_len: usize) -> Self {
        self.pairs.insert(set, get);
        self.keys.insert(get, key_len.min(ARGS_LEN));
        self
    }

    /// Seed one keyed register of a getter: a getter request whose leading args equal
    /// `body[..key_len]` answers `body` until a setter overwrites it.
    #[must_use]
    pub fn seeding(self, get: (u8, u8), body: &[u8]) -> Self {
        let k = self.keys.get(&get).copied().unwrap_or(0).min(body.len());
        lock(&self.registers).insert((get, body[..k].to_vec()), body.to_vec());
        self
    }

    /// Queue a misbehaviour. Faults are consumed in order, one per conversation.
    #[must_use]
    pub fn faulting(self, fault: Fault) -> Self {
        lock(&self.faults).push_back(fault);
        self
    }

    /// Queue a fault on an already-shared phantom.
    pub fn inject(&self, fault: Fault) {
        lock(&self.faults).push_back(fault);
    }

    /// Unplug the device: every later call errors.
    pub fn unplug(&self) {
        self.yanked.store(true, Ordering::SeqCst);
    }

    /// Every request buffer received, in order.
    #[must_use]
    pub fn log(&self) -> Vec<Vec<u8>> {
        lock(&self.log).clone()
    }

    /// `(class, id)` of every request received, in order: the usual assertion shape.
    #[must_use]
    pub fn asked(&self) -> Vec<(u8, u8)> {
        lock(&self.log)
            .iter()
            .filter(|b| b.len() > 8)
            .map(|b| (b[7], b[8]))
            .collect()
    }

    /// The argument bytes (80) of every request to `(class, id)`, in order.
    #[must_use]
    pub fn args_sent(&self, class: u8, id: u8) -> Vec<Vec<u8>> {
        lock(&self.log)
            .iter()
            .filter(|b| b.len() >= BUF_LEN && b[7] == class && b[8] == id)
            .map(|b| b[9..9 + ARGS_LEN].to_vec())
            .collect()
    }

    /// Mint another handle onto this phantom (shared state and wire lock).
    pub fn handle(self: &Arc<Self>) -> MockHandle {
        MockHandle(Arc::clone(self))
    }

    fn register_key(&self, get: (u8, u8), args: &[u8]) -> ((u8, u8), Vec<u8>) {
        let k = self.keys.get(&get).copied().unwrap_or(0);
        (get, args[..k.min(args.len())].to_vec())
    }

    fn answer_for(&self, class: u8, id: u8, args: &[u8]) -> Answer {
        if let Some(stored) = lock(&self.registers).get(&self.register_key((class, id), args)) {
            return Answer::Success(stored.clone());
        }
        match self.answers.get(&(class, id)) {
            Some(a) => a.clone(),
            None if self.parrot || self.pairs.contains_key(&(class, id)) => Answer::Echo,
            None => Answer::Status(5),
        }
    }

    fn converse(&self, req: &[u8]) -> Result<()> {
        if self.yanked.load(Ordering::SeqCst) {
            bail!("device disconnected");
        }
        lock(&self.log).push(req.to_vec());
        let fault = lock(&self.faults).pop_front();
        match fault {
            Some(Fault::Blip) => bail!("transient I/O error (injected)"),
            Some(Fault::Yank) => {
                self.yanked.store(true, Ordering::SeqCst);
                bail!("device disconnected (injected)");
            }
            _ => {}
        }
        if req.len() < BUF_LEN {
            bail!("short request: {} bytes", req.len());
        }
        let (tx, size, class, id) = (req[2], req[6], req[7], req[8]);
        let args = &req[9..9 + ARGS_LEN];
        if let Some(&get) = self.pairs.get(&(class, id)) {
            let key = self.register_key(get, args);
            lock(&self.registers).insert(key, args.to_vec());
        }
        let (status, body) = match self.answer_for(class, id, args) {
            Answer::Success(b) => (2u8, b),
            Answer::Status(s) => (s, Vec::new()),
            Answer::Echo => (2u8, Vec::new()),
        };
        let mut reply = Report::command(tx, class, id, size);
        reply.status = status;
        let n = body.len().min(ARGS_LEN);
        reply.args[..n].copy_from_slice(&body[..n]);
        let mut truncate = 0;
        match &fault {
            Some(Fault::Silence) => {
                *lock(&self.pending) = None;
                return Ok(());
            }
            Some(Fault::CrossTalk) => reply.id = id.wrapping_add(1),
            Some(Fault::Garbage(g)) => {
                reply.args = [0; ARGS_LEN];
                let n = g.len().min(ARGS_LEN);
                reply.args[..n].copy_from_slice(&g[..n]);
            }
            Some(Fault::ShortRead(n)) => truncate = *n,
            _ => {}
        }
        let mut frame = reply.to_buf();
        if fault == Some(Fault::CrcCorrupt) {
            frame[89] = crc(&frame) ^ 0xFF;
        }
        *lock(&self.pending) = Some(Pending { frame, truncate });
        Ok(())
    }

    fn deliver(&self, out: &mut [u8]) -> Result<usize> {
        if self.yanked.load(Ordering::SeqCst) {
            bail!("device disconnected");
        }
        let pending = lock(&self.pending);
        let Some(p) = pending.as_ref() else {
            // Nothing owed (silence): the pipe still holds whatever was last there - a blank frame.
            let n = out.len().min(BUF_LEN);
            out[..n].fill(0);
            return Ok(n);
        };
        let n = if p.truncate > 0 {
            p.truncate.min(out.len()).min(BUF_LEN)
        } else {
            out.len().min(BUF_LEN)
        };
        out[..n].copy_from_slice(&p.frame[..n]);
        Ok(n)
    }
}

/// Adapter that plugs a shared [`MockDevice`] into the transport bus.
pub struct Plugged(pub Arc<MockDevice>);

impl Phantom for Plugged {
    fn info(&self) -> HidDeviceInfo {
        self.0.info.clone()
    }
    fn open(&self) -> Result<Box<dyn Transport>> {
        if self.0.yanked.load(Ordering::SeqCst) {
            bail!("device disconnected");
        }
        Ok(Box::new(self.0.handle()))
    }
}

/// One opened handle onto a [`MockDevice`].
pub struct MockHandle(Arc<MockDevice>);

impl Transport for MockHandle {
    fn set_feature(&self, buf: &[u8]) -> Result<()> {
        self.0.converse(buf)
    }
    fn get_feature(&self, buf: &mut [u8]) -> Result<usize> {
        self.0.deliver(buf)
    }
    fn wire_lock(&self) -> Option<Arc<WireLock>> {
        Some(self.0.wire.clone())
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use n2_wire::{Status, razer_reply_status};

    fn ask(
        h: &MockHandle,
        tx: u8,
        class: u8,
        id: u8,
        args: &[u8],
    ) -> (Result<usize>, [u8; BUF_LEN]) {
        h.set_feature(&Report::with_args(tx, class, id, 7, args).to_buf())
            .unwrap();
        let mut out = [0u8; BUF_LEN];
        let n = h.get_feature(&mut out);
        (n, out)
    }

    fn dev() -> Arc<MockDevice> {
        Arc::new(MockDevice::razer(0xA7, "Phantom").answering(4, 0x85, &[0, 3, 0x20, 3, 0x20]))
    }

    #[test]
    fn answers_unknown_is_unsupported_and_known_is_framed_correctly() {
        let d = dev();
        let h = d.handle();
        let (n, f) = ask(&h, 0x1F, 4, 0x85, &[]);
        assert_eq!(n.unwrap(), BUF_LEN);
        assert_eq!(razer_reply_status(&f, 0x1F, 4, 0x85), Some(Status::Success));
        assert_eq!(&f[9..14], &[0, 3, 0x20, 3, 0x20]);
        let (_, f) = ask(&h, 0x1F, 9, 9, &[]);
        assert_eq!(
            razer_reply_status(&f, 0x1F, 9, 9),
            Some(Status::Unsupported)
        );
        assert_eq!(d.asked(), vec![(4, 0x85), (9, 9)]);
    }

    #[test]
    fn parrot_says_success_with_an_empty_body_to_anything() {
        let d = Arc::new(MockDevice::razer(1, "Seiren").parroting());
        let (_, f) = ask(&d.handle(), 1, 0x77, 0x33, &[]);
        assert_eq!(razer_reply_status(&f, 1, 0x77, 0x33), Some(Status::Success));
        assert!(f[9..89].iter().all(|b| *b == 0));
    }

    #[test]
    fn stateful_pair_makes_a_write_visible_to_the_getter() {
        let d = Arc::new(
            MockDevice::razer(1, "P")
                .answering(4, 0x85, &[0, 1, 0x90, 1, 0x90])
                .stateful((4, 5), (4, 0x85)),
        );
        let h = d.handle();
        let (_, f) = ask(&h, 1, 4, 5, &[0, 0x0F, 0xA0, 0x0F, 0xA0]);
        assert_eq!(razer_reply_status(&f, 1, 4, 5), Some(Status::Success));
        let (_, f) = ask(&h, 1, 4, 0x85, &[]);
        assert_eq!(
            &f[9..14],
            &[0, 0x0F, 0xA0, 0x0F, 0xA0],
            "getter returns what was written"
        );
        assert_eq!(d.args_sent(4, 5).len(), 1);
    }

    #[test]
    fn keyed_registers_keep_planes_and_buttons_apart() {
        let d = Arc::new(
            MockDevice::razer(1, "P")
                .stateful_keyed((4, 5), (4, 0x85), 1)
                .seeding((4, 0x85), &[0, 0x03, 0x20])
                .stateful_keyed((2, 0x0C), (2, 0x8C), 3),
        );
        let h = d.handle();
        let _ = ask(&h, 1, 4, 5, &[1, 0x0F, 0xA0]);
        assert_eq!(
            &ask(&h, 1, 4, 0x85, &[1]).1[9..12],
            &[1, 0x0F, 0xA0],
            "the persist plane holds the write"
        );
        assert_eq!(
            &ask(&h, 1, 4, 0x85, &[0]).1[9..12],
            &[0, 0x03, 0x20],
            "the volatile plane keeps its seed"
        );
        let _ = ask(&h, 1, 2, 0x0C, &[0, 0x40, 0, 2, 2, 0, 0x04]);
        let _ = ask(&h, 1, 2, 0x0C, &[0, 0x41, 0, 2, 2, 0, 0x05]);
        assert_eq!(ask(&h, 1, 2, 0x8C, &[0, 0x40, 0]).1[15], 0x04);
        assert_eq!(ask(&h, 1, 2, 0x8C, &[0, 0x41, 0]).1[15], 0x05);
        let (_, f) = ask(&h, 1, 2, 0x8C, &[0, 0x42, 0]);
        assert_eq!(
            razer_reply_status(&f, 1, 2, 0x8C),
            Some(Status::Unsupported),
            "an unwritten, unseeded register"
        );
        // the profile byte is part of the key: an onboard slot is its own register
        let _ = ask(&h, 1, 2, 0x0C, &[2, 0x40, 0, 2, 2, 0, 0x06]);
        assert_eq!(ask(&h, 1, 2, 0x8C, &[2, 0x40, 0]).1[15], 0x06);
        assert_eq!(
            ask(&h, 1, 2, 0x8C, &[0, 0x40, 0]).1[15],
            0x04,
            "the direct profile keeps its own record"
        );
        let (_, f) = ask(&h, 1, 2, 0x8C, &[3, 0x40, 0]);
        assert_eq!(
            razer_reply_status(&f, 1, 2, 0x8C),
            Some(Status::Unsupported),
            "another slot is untouched"
        );
    }

    #[test]
    fn the_naga_phantom_reports_its_active_onboard_slot() {
        let d = crate::naga();
        let (_, f) = ask(&d.handle(), 1, 0x05, 0x84, &[]);
        assert_eq!(f[9], crate::NAGA_ACTIVE_SLOT);
    }

    #[test]
    fn each_fault_has_its_documented_effect() {
        let h = |f: Fault| {
            let d = dev();
            d.inject(f);
            d
        };
        // Silence: the reply does not echo the request.
        let d = h(Fault::Silence);
        let (_, f) = ask(&d.handle(), 0x1F, 4, 0x85, &[]);
        assert_eq!(razer_reply_status(&f, 0x1F, 4, 0x85), None);
        // CrossTalk: echoes a different id.
        let d = h(Fault::CrossTalk);
        let (_, f) = ask(&d.handle(), 0x1F, 4, 0x85, &[]);
        assert_eq!(razer_reply_status(&f, 0x1F, 4, 0x85), None);
        assert_eq!(f[8], 0x86);
        // Garbage replaces the body; frame still valid.
        let d = h(Fault::Garbage(vec![0xDE, 0xAD]));
        let (_, f) = ask(&d.handle(), 0x1F, 4, 0x85, &[]);
        assert_eq!(&f[9..11], &[0xDE, 0xAD]);
        assert_eq!(razer_reply_status(&f, 0x1F, 4, 0x85), Some(Status::Success));
        // CrcCorrupt: rejected by the validating decoder.
        let d = h(Fault::CrcCorrupt);
        let (_, f) = ask(&d.handle(), 0x1F, 4, 0x85, &[]);
        assert_eq!(razer_reply_status(&f, 0x1F, 4, 0x85), None);
        // ShortRead: fewer bytes reported, tail untouched.
        let d = h(Fault::ShortRead(10));
        let hd = d.handle();
        hd.set_feature(&Report::with_args(1, 4, 0x85, 7, &[]).to_buf())
            .unwrap();
        let mut out = [0xEEu8; BUF_LEN];
        assert_eq!(hd.get_feature(&mut out).unwrap(), 10);
        assert_eq!(out[10], 0xEE);
    }

    #[test]
    fn pass_aims_a_later_fault() {
        let d = dev();
        d.inject(Fault::Pass);
        d.inject(Fault::CrcCorrupt);
        let h = d.handle();
        let (_, f) = ask(&h, 0x1F, 4, 0x85, &[]);
        assert_eq!(razer_reply_status(&f, 0x1F, 4, 0x85), Some(Status::Success));
        let (_, f) = ask(&h, 0x1F, 4, 0x85, &[]);
        assert_eq!(
            razer_reply_status(&f, 0x1F, 4, 0x85),
            None,
            "second one hit"
        );
    }

    #[test]
    fn blip_recovers_but_yank_is_permanent() {
        let d = dev();
        d.inject(Fault::Blip);
        let h = d.handle();
        assert!(
            h.set_feature(&Report::command(1, 4, 0x85, 7).to_buf())
                .is_err()
        );
        assert!(
            h.set_feature(&Report::command(1, 4, 0x85, 7).to_buf())
                .is_ok(),
            "blip is one-shot"
        );
        d.inject(Fault::Yank);
        assert!(
            h.set_feature(&Report::command(1, 4, 0x85, 7).to_buf())
                .is_err()
        );
        assert!(
            h.set_feature(&Report::command(1, 4, 0x85, 7).to_buf())
                .is_err()
        );
        assert!(h.get_feature(&mut [0u8; BUF_LEN]).is_err());
        assert!(
            Plugged(d).open().is_err(),
            "an unplugged device cannot be reopened"
        );
    }

    #[test]
    fn handles_share_state_and_the_wire_lock() {
        let d = dev();
        let (a, b) = (d.handle(), d.handle());
        let _ = ask(&a, 1, 4, 0x85, &[]);
        let _ = ask(&b, 1, 4, 0x85, &[]);
        assert_eq!(d.asked().len(), 2);
        assert!(Arc::ptr_eq(
            &a.wire_lock().unwrap(),
            &b.wire_lock().unwrap()
        ));
    }

    #[test]
    fn installs_on_the_bus_and_opens_through_the_transport_api() {
        let _l = crate::lock();
        let d = dev();
        let _g = crate::bus(std::slice::from_ref(&d));
        let found = n2_transport::enumerate().unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!(
            (found[0].vid, found[0].pid, found[0].feature_len),
            (0x1532, 0xA7, 91)
        );
        let t = n2_transport::open_path(&found[0].path).unwrap();
        t.set_feature(&Report::command(1, 4, 0x85, 7).to_buf())
            .unwrap();
        let mut out = [0u8; BUF_LEN];
        assert_eq!(t.get_feature(&mut out).unwrap(), BUF_LEN);
        assert_eq!(d.asked(), vec![(4, 0x85)]);
        d.unplug();
        assert!(n2_transport::open_path(&found[0].path).is_err());
    }
}
