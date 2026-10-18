//! [`Device`]: one open control pipe plus the definition that describes it.
//!
//! Reads are free ([`Device::exec_dynamic`], [`Device::run`]). Setter opcodes (id high bit clear)
//! are REFUSED by every read entry point and can only be issued through `Device::exec_setter`,
//! which is `pub(crate)`: outside this crate the only way to a setter is [`crate::WriteGate`], a
//! compiler-enforced rule. Inside the crate only the `writes` module calls it. Even then only
//! opcodes the project knows (the protocol ledger, or the definition's own `[lighting]` commands)
//! are admitted, so a typo'd or hostile definition cannot make the device execute an unknown setter.

use crate::wire_exec::{self, PollPolicy};
use anyhow::{Context, Result, bail};
use n2_data::ledger;
use n2_data::{CommandSpec, DeviceDef};
use n2_transport::{DevicePath, HidDeviceInfo, Transport};
use n2_wire::ARGS_LEN;

/// A setter command the gate wants sent: explicit transaction id (`None` = the definition default),
/// opcode, data size and argument bytes. A borrowed view: built only to be read by
/// `Device::exec_setter`. Crate-private, like the setter path itself.
pub(crate) struct SetterCall<'a> {
    pub(crate) tx: Option<u8>,
    pub(crate) class: u8,
    pub(crate) id: u8,
    pub(crate) size: u8,
    pub(crate) args: &'a [u8],
}

/// An open device: its definition, the PID it answered on, and a feature-report transport.
pub struct Device {
    pub def: DeviceDef,
    pub pid: u16,
    /// Stable physical-unit identity shared by that unit's HID collections.
    pub unit: String,
    transport: Box<dyn Transport>,
    poll: PollPolicy,
}

impl std::fmt::Debug for Device {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Device")
            .field("name", &self.def.name)
            .field("pid", &self.pid)
            .field("unit", &self.unit)
            .finish_non_exhaustive()
    }
}

impl Device {
    /// Wrap an already-open transport (tests, mocks).
    #[must_use]
    pub fn with_transport(def: DeviceDef, pid: u16, transport: Box<dyn Transport>) -> Self {
        Device {
            def,
            pid,
            unit: format!("pid:{pid:04x}"),
            transport,
            poll: PollPolicy::DEFAULT,
        }
    }

    /// Open the control pipe at `path`.
    pub fn open_path(def: DeviceDef, pid: u16, path: &DevicePath) -> Result<Self> {
        let transport = n2_transport::open_path(path)?;
        Ok(Device {
            def,
            pid,
            unit: n2_transport::path_instance(&path.as_os_str().to_string_lossy()),
            transport,
            poll: PollPolicy::DEFAULT,
        })
    }

    /// Open the control interface of `(def, pid)` among the enumerated HID collections.
    pub fn open(def: DeviceDef, pid: u16) -> Result<Self> {
        let info = n2_transport::enumerate()?
            .into_iter()
            .find(|i| i.vid == def.vendor_id && i.pid == pid && matches_control(&def, i))
            .context("control interface not found (is the device connected?)")?;
        Device::open_path(def, pid, &info.path)
    }

    /// Replace the reply-wait policy (tests use a fast one).
    #[must_use]
    pub fn with_poll(mut self, poll: PollPolicy) -> Self {
        self.poll = poll;
        self
    }

    /// Run a registry command (reads only) and return the 80-byte reply body.
    pub fn exec(&self, cmd: &CommandSpec) -> Result<[u8; ARGS_LEN]> {
        self.exec_dynamic_tx(
            cmd.transaction_id.unwrap_or(self.def.transaction_id),
            cmd.class,
            cmd.id,
            cmd.size,
            &cmd.args,
        )
    }

    /// Run an ad-hoc `(class, id, size, args)` READ with the definition's transaction id. Setter
    /// opcodes are refused here: writes go through [`crate::WriteGate`].
    pub fn exec_dynamic(&self, class: u8, id: u8, size: u8, args: &[u8]) -> Result<[u8; ARGS_LEN]> {
        self.exec_dynamic_tx(self.def.transaction_id, class, id, size, args)
    }

    /// [`Device::exec_dynamic`] with an explicit transaction id.
    pub fn exec_dynamic_tx(
        &self,
        tx: u8,
        class: u8,
        id: u8,
        size: u8,
        args: &[u8],
    ) -> Result<[u8; ARGS_LEN]> {
        wire_exec::read_exec(
            self.transport.as_ref(),
            self.poll,
            tx,
            class,
            id,
            size,
            args,
        )
    }

    /// Run a named registry command.
    pub fn run(&self, name: &str) -> Result<[u8; ARGS_LEN]> {
        self.exec(self.named(name)?)
    }

    /// Run a named registry command with caller-supplied arguments (codes stay in the registry,
    /// values come from the call). Reads only.
    pub fn run_args(&self, name: &str, args: &[u8]) -> Result<[u8; ARGS_LEN]> {
        let cmd = self.named(name)?;
        self.exec_dynamic_tx(
            cmd.transaction_id.unwrap_or(self.def.transaction_id),
            cmd.class,
            cmd.id,
            cmd.size,
            args,
        )
    }

    fn named(&self, name: &str) -> Result<&CommandSpec> {
        self.def
            .command(name)
            .with_context(|| format!("device '{}' has no command '{name}'", self.def.name))
    }

    /// Is `(class, id)` a setter this project knows how to issue: a ledger setter, or one of the
    /// definition's own `[lighting]` commands? Everything else stays gated.
    #[must_use]
    pub fn knows_setter(&self, class: u8, id: u8) -> bool {
        if !wire_exec::is_setter(class, id) {
            return false;
        }
        if ledger::ALL.iter().any(|o| o.class == class && o.id == id) {
            return true;
        }
        self.def.lighting.as_ref().is_some_and(|l| {
            [
                Some(&l.effect),
                l.custom_frame.as_ref(),
                l.brightness.as_ref(),
            ]
            .into_iter()
            .flatten()
            .any(|c| c.class == class && c.id == id)
        })
    }

    /// Send a SETTER. This is the single place a setter opcode reaches the wire. Crate-private so
    /// that only [`crate::WriteGate`] (the `writes` module) can reach it. Refuses anything that is
    /// not a known setter.
    pub(crate) fn exec_setter(&self, call: &SetterCall<'_>) -> Result<[u8; ARGS_LEN]> {
        if !self.knows_setter(call.class, call.id) {
            bail!(
                "setter {:#04x}/{:#04x} is not a known writable opcode; refusing to send it",
                call.class,
                call.id
            );
        }
        wire_exec::converse(
            self.transport.as_ref(),
            self.poll,
            call.tx.unwrap_or(self.def.transaction_id),
            call.class,
            call.id,
            call.size,
            call.args,
        )
    }
}

/// Is the HID collection `info` this definition's control pipe?
#[must_use]
pub fn matches_control(def: &DeviceDef, info: &HidDeviceInfo) -> bool {
    def.matches_control_parts(info.usage_page, info.usage, info.feature_len)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::registry::builtin_def;
    use crate::testutil::naga_over;
    use n2_testkit::MockDevice;
    use std::sync::Arc;

    #[test]
    fn exec_runs_named_reads_and_uses_baked_args() {
        let m = Arc::new(MockDevice::razer(0xA7, "n").answering(0x0F, 0x84, &[0, 4, 128]));
        let d = naga_over(&m);
        assert_eq!(d.run("brightness").unwrap()[2], 128);
        // the `brightness` getter bakes args [0x00, 0x04]
        assert_eq!(&m.args_sent(0x0F, 0x84)[0][..2], &[0, 4]);
        assert!(
            d.run("no_such")
                .unwrap_err()
                .to_string()
                .contains("no command")
        );
    }

    #[test]
    fn exec_dynamic_refuses_setters_even_known_ones() {
        let m = Arc::new(MockDevice::razer(0xA7, "n"));
        let d = naga_over(&m);
        for (c, i) in [(4u8, 0x05u8), (0, 0x04), (0x0F, 0x02), (0xFE, 0x01)] {
            assert!(d.exec_dynamic(c, i, 1, &[]).is_err());
        }
        assert!(d.run("set_dpi").is_err(), "a registry setter is not a read");
        assert!(m.asked().is_empty(), "nothing reached the wire");
    }

    #[test]
    fn exec_setter_admits_ledger_and_lighting_opcodes_only() {
        let m = Arc::new(
            MockDevice::razer(0xA7, "n")
                .answering(4, 5, &[])
                .answering(0x0F, 2, &[]),
        );
        let d = naga_over(&m);
        assert!(d.knows_setter(4, 5), "ledger set_dpi");
        assert!(d.knows_setter(0x0F, 2), "the def's lighting effect");
        assert!(!d.knows_setter(0xFE, 0x10), "unknown stays gated");
        assert!(!d.knows_setter(4, 0x85), "a getter is not a setter");
        let call = |class, id| SetterCall {
            tx: None,
            class,
            id,
            size: 1,
            args: &[],
        };
        assert!(d.exec_setter(&call(4, 5)).is_ok());
        assert!(d.exec_setter(&call(0x0F, 2)).is_ok());
        let e = d.exec_setter(&call(0xFE, 0x10)).unwrap_err();
        assert!(e.to_string().contains("not a known writable opcode"), "{e}");
        assert!(d.exec_setter(&call(4, 0x85)).is_err());
        assert_eq!(m.asked(), vec![(4, 5), (0x0F, 2)]);
    }

    #[test]
    fn per_command_transaction_override_is_honoured() {
        let d0 = builtin_def("blackwidow").unwrap();
        let m = Arc::new(MockDevice::razer(0x221, "k").answering(3, 0x0A, &[]));
        let d = Device::with_transport(d0, 0x221, Box::new(m.handle())).with_poll(PollPolicy::TEST);
        // lighting.effect carries transaction_id 0x3F; the def default is 0xFF
        let tx = d
            .def
            .lighting
            .as_ref()
            .unwrap()
            .effect
            .transaction_id
            .unwrap();
        assert_eq!(tx, 0x3F);
        d.exec_setter(&SetterCall {
            tx: Some(tx),
            class: 3,
            id: 0x0A,
            size: 8,
            args: &[6, 1, 2, 3],
        })
        .unwrap();
        assert_eq!(m.log()[0][2], 0x3F);
        d.exec_setter(&SetterCall {
            tx: None,
            class: 3,
            id: 0x0A,
            size: 8,
            args: &[],
        })
        .unwrap();
        assert_eq!(m.log()[1][2], 0xFF);
    }

    #[test]
    fn open_path_goes_through_the_bus_and_matches_control_pipes() {
        let _l = n2_testkit::lock();
        let m = Arc::new(MockDevice::razer(0xA7, "Naga").answering(0x00, 0x81, &[1, 2]));
        let _g = n2_testkit::bus(std::slice::from_ref(&m));
        let def = builtin_def("naga").unwrap();
        let d = Device::open(def.clone(), 0xA7)
            .unwrap()
            .with_poll(PollPolicy::TEST);
        assert_eq!(d.run("firmware_version").unwrap()[..2], [1, 2]);
        assert!(d.unit.contains("vid_1532&pid_00a7"), "{}", d.unit);
        let none = Device::open(def, 0xA8).err().unwrap();
        assert!(none.to_string().contains("not found"), "{none}");
    }
}
