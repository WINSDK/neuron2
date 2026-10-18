//! Finding and opening devices: which connected control pipes the registry recognises, which it
//! does not, and picking exactly one for a command.

use crate::out::pid_hex;
use anyhow::{Context, Result, bail};
use n2_data::{Capability, DeviceDef};
use n2_device::{Connected, Device, RAZER_FEATURE_LEN, RAZER_VID, Registry};
use n2_transport::HidDeviceInfo;
use std::borrow::Cow;

/// Every connected control pipe a definition covers, best link first, one per physical unit.
pub fn connected(reg: &Registry) -> Result<Vec<Connected<'_>>> {
    reg.connected().context("enumerating HID devices")
}

/// Razer control pipes connected whose pid no definition owns: one `(pipe, name)` per pid.
pub fn unknown(reg: &Registry) -> Result<Vec<(HidDeviceInfo, String)>> {
    let infos = n2_transport::enumerate().context("enumerating HID devices")?;
    let mut out: Vec<(HidDeviceInfo, String)> = Vec::new();
    for i in infos {
        if i.vid != RAZER_VID || i.feature_len != RAZER_FEATURE_LEN || reg.knows_pid(i.vid, i.pid) {
            continue;
        }
        if out.iter().any(|(j, _)| j.pid == i.pid) {
            continue;
        }
        let name = if i.product.is_empty() {
            format!("Razer device {}", pid_hex(i.pid))
        } else {
            i.product.clone()
        };
        out.push((i, name));
    }
    Ok(out)
}

/// What a command needs from a device.
#[derive(Clone, Copy)]
pub enum Need {
    /// The definition supports this capability.
    Cap(Capability),
    /// The definition supports at least one of these capabilities.
    AnyOf(&'static [Capability]),
}

impl Need {
    fn holds(self, def: &DeviceDef) -> bool {
        match self {
            Need::Cap(c) => def.supports(c),
            Need::AnyOf(cs) => cs.iter().any(|c| def.supports(*c)),
        }
    }

    fn label(self) -> Cow<'static, str> {
        match self {
            Need::Cap(c) => Cow::Borrowed(c.label()),
            Need::AnyOf(cs) => Cow::Owned(
                cs.iter()
                    .map(|c| c.label())
                    .collect::<Vec<_>>()
                    .join(" or "),
            ),
        }
    }
}

/// Whether a command reads or writes; a write refuses to guess between several devices.
#[derive(PartialEq)]
pub enum Intent {
    Read,
    Write,
}

/// Connected devices (optionally only `pid`) whose definition satisfies `need`.
pub fn candidates(reg: &Registry, pid: Option<u16>, need: Need) -> Result<Vec<Connected<'_>>> {
    Ok(connected(reg)?
        .into_iter()
        .filter(|c| pid.is_none_or(|p| c.info.pid == p) && need.holds(c.def))
        .collect())
}

/// Resolve exactly one device for a command and open it.
///
/// Reads take the first match. Writes refuse to guess: with several matches and no `--pid` they
/// stop and list them.
pub fn resolve(reg: &Registry, pid: Option<u16>, need: Need, intent: Intent) -> Result<Device> {
    let found = candidates(reg, pid, need)?;
    match found.as_slice() {
        [] => Err(none_found(reg, pid, &need.label())),
        [one] => one.open(),
        many if intent == Intent::Write => {
            let list: Vec<String> = many
                .iter()
                .map(|c| format!("{} {}", c.def.name, pid_hex(c.info.pid)))
                .collect();
            bail!(
                "several devices match ({}); pass --pid to choose",
                list.join(", ")
            )
        }
        [first, ..] => first.open(),
    }
}

/// Resolve any one connected recognised device (for `info`), also returning its 1-based position
/// and how many devices were connected.
pub fn resolve_any(reg: &Registry, pid: Option<u16>) -> Result<(Device, usize, usize)> {
    let all = connected(reg)?;
    let total = all.len();
    if total == 0 {
        return Err(none_found(reg, None, "any command"));
    }
    let idx = match pid {
        Some(p) => match all.iter().position(|c| c.info.pid == p) {
            Some(i) => i,
            None => bail!(
                "no connected device has pid {} (see `neuron2 list`)",
                pid_hex(p)
            ),
        },
        None => 0,
    };
    Ok((all[idx].open()?, idx + 1, total))
}

fn none_found(reg: &Registry, pid: Option<u16>, what: &str) -> anyhow::Error {
    if let Ok(u) = unknown(reg)
        && let Some((i, name)) = u.iter().find(|(i, _)| pid.is_none_or(|p| i.pid == p))
    {
        return anyhow::anyhow!("{name} (pid {}) is not known yet", pid_hex(i.pid));
    }
    match pid {
        Some(p) => anyhow::anyhow!(
            "no connected device with pid {} supports {what}",
            pid_hex(p)
        ),
        None => anyhow::anyhow!("no recognized Razer device connected that supports {what}"),
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::testing::{naga_def, naga_phantom};
    use std::sync::Arc;

    #[test]
    fn connected_and_unknown_split_by_registry() {
        let _l = n2_testkit::lock();
        let reg = Registry::from_defs(vec![naga_def()]);
        let _g = n2_testkit::bus(&[
            Arc::new(naga_phantom()),
            Arc::new(n2_testkit::MockDevice::razer(0x1234, "Mystery Mouse")),
        ]);
        let c = connected(&reg).unwrap();
        assert_eq!(c.len(), 1);
        assert_eq!(c[0].def.name, "Razer Naga V2 Pro");
        assert_eq!(c[0].mode_name(), Some("wired"));
        let u = unknown(&reg).unwrap();
        assert_eq!(u.len(), 1);
        assert_eq!(u[0].1, "Mystery Mouse");
    }

    #[test]
    fn resolve_reports_missing_unknown_and_ambiguous() {
        let _l = n2_testkit::lock();
        let reg = Registry::from_defs(vec![naga_def()]);
        {
            let _g = n2_testkit::bus(&[]);
            let e = resolve(&reg, None, Need::Cap(Capability::Dpi), Intent::Read)
                .err()
                .unwrap();
            assert!(format!("{e}").contains("no recognized Razer device"), "{e}");
        }
        {
            let _g = n2_testkit::bus(&[Arc::new(n2_testkit::MockDevice::razer(
                0x1234,
                "Mystery Mouse",
            ))]);
            let e = resolve(&reg, None, Need::Cap(Capability::Dpi), Intent::Read)
                .err()
                .unwrap();
            assert!(format!("{e}").contains("is not known yet"), "{e}");
        }
        {
            let mut def_b = naga_def();
            def_b.name = "Test Naga B".into();
            def_b.modes = vec![n2_data::Mode {
                name: "wired".into(),
                product_id: 0xb0,
            }];
            let reg2 = Registry::from_defs(vec![naga_def(), def_b]);
            let _g = n2_testkit::bus(&[
                Arc::new(naga_phantom()),
                Arc::new(n2_testkit::MockDevice::razer(0xb0, "B")),
            ]);
            let e = resolve(&reg2, None, Need::Cap(Capability::Dpi), Intent::Write)
                .err()
                .unwrap();
            assert!(format!("{e}").contains("several devices match"), "{e}");
            assert!(resolve(&reg2, None, Need::Cap(Capability::Dpi), Intent::Read).is_ok());
            assert!(resolve(&reg2, Some(0xb0), Need::Cap(Capability::Dpi), Intent::Write).is_ok());
        }
    }
}
