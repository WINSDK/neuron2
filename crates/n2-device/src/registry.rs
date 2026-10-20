//! The [`Registry`]: every known device definition, in trust order.
//!
//! Load order is trust order, and resolution is first-match-wins: built-in definitions, then the
//! user's curated `devices/*.toml`, then the synthesized `devices/auto/*.toml`. A later definition
//! that adds no new `(vendor, pid)` is dead weight (curated shadows auto) and is dropped.

use crate::device::{Device, matches_control};
use crate::{RAZER_FEATURE_LEN, RAZER_VID, is_razer_control_pipe};
use anyhow::{Context, Result, bail};
use n2_data::{Capability, DefOrigin, DeviceDef, ErrorKind};
use n2_transport::HidDeviceInfo;
use n2_wire::ARGS_LEN;
use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

/// `(short name, TOML source)` of the definitions compiled into the binary.
const BUILTINS: &[(&str, &str)] = &[
    ("naga", include_str!("../devices/razer-naga-v2-pro.toml")),
    (
        "blackwidow",
        include_str!("../devices/razer-blackwidow-chroma-v2.toml"),
    ),
];

/// Parse and validate one definition from TOML text.
pub fn parse_def(src: &str) -> Result<DeviceDef> {
    let def: DeviceDef = toml::from_str(src).context("device definition does not parse")?;
    validate_def(&def)?;
    Ok(def)
}

/// Reject definitions this tool must not drive: wrong vendor (Razer only), a control pipe that is
/// not the 91-byte `razer_report` pipe, command sizes/arguments that cannot fit a report, or no
/// product ids at all.
pub fn validate_def(def: &DeviceDef) -> Result<()> {
    if def.vendor_id != RAZER_VID {
        bail!(
            "'{}': vendor {:#06x} is not Razer ({RAZER_VID:#06x}); only Razer devices are supported",
            def.name,
            def.vendor_id
        );
    }
    if def.control_interface.feature_report_len != RAZER_FEATURE_LEN {
        bail!(
            "'{}': control pipe feature report length {} is not the razer_report length {RAZER_FEATURE_LEN}",
            def.name,
            def.control_interface.feature_report_len
        );
    }
    if def.modes.is_empty() {
        bail!("'{}': declares no product ids (no [[modes]])", def.name);
    }
    if def.onboard_profiles > n2_data::ButtonSlot::MAX_ONBOARD {
        bail!(
            "'{}': onboard_profiles = {} but the button protocol addresses at most {} onboard slots",
            def.name,
            def.onboard_profiles,
            n2_data::ButtonSlot::MAX_ONBOARD
        );
    }
    let lighting = def.lighting.iter().flat_map(|l| {
        [
            Some(&l.effect),
            l.custom_frame.as_ref(),
            l.brightness.as_ref(),
        ]
        .into_iter()
        .flatten()
    });
    for c in def.commands.values().chain(lighting) {
        if usize::from(c.size) > ARGS_LEN || c.args.len() > ARGS_LEN {
            bail!(
                "'{}': command {:#04x}/{:#04x} does not fit a {ARGS_LEN}-byte report body",
                def.name,
                c.class,
                c.id
            );
        }
    }
    Ok(())
}

/// A built-in definition by short name (`"naga"`, `"blackwidow"`).
#[must_use]
pub fn builtin_def(short: &str) -> Option<DeviceDef> {
    let (_, src) = BUILTINS.iter().find(|(n, _)| *n == short)?;
    parse_def(src).ok()
}

/// A connected device: the registry definition that drives its control pipe (borrowed) and the
/// enumerated pipe.
pub struct Connected<'r> {
    pub def: &'r DeviceDef,
    pub info: HidDeviceInfo,
}

impl Connected<'_> {
    /// Open the control pipe.
    pub fn open(&self) -> Result<Device> {
        Device::open_path(self.def.clone(), self.info.pid, &self.info.path)
    }

    /// The link-mode name (`wired` / `dongle` / ...) of the pid this pipe enumerated on.
    #[must_use]
    pub fn mode_name(&self) -> Option<&str> {
        self.def.mode_for(self.info.pid).map(|m| m.name.as_str())
    }
}

/// The set of known device definitions.
#[derive(Default)]
pub struct Registry {
    pub devices: Vec<DeviceDef>,
}

impl Registry {
    /// Load built-in and run-root definitions. Unreadable or invalid user files are skipped; use
    /// [`Registry::load_with_warnings`] to learn which and why.
    pub fn load() -> Result<Self> {
        Ok(Self::load_with_warnings()?.0)
    }

    /// Only the compiled-in definitions.
    pub fn builtin() -> Result<Self> {
        let mut devices = Vec::new();
        for (name, src) in BUILTINS {
            devices.push(parse_def(src).with_context(|| format!("built-in definition '{name}'"))?);
        }
        Ok(Registry { devices })
    }

    /// Built-ins, then `<run root>/devices/*.toml` (curated), then `<run root>/devices/auto/*.toml`.
    /// A user file that fails to read, parse or validate is skipped and reported.
    pub fn load_with_warnings() -> Result<(Self, Vec<String>)> {
        let mut reg = Self::builtin()?;
        let mut warnings = Vec::new();
        for (dir, origin) in [
            (n2_fs::paths::devices_dir(), DefOrigin::Curated),
            (n2_fs::paths::devices_auto_dir(), DefOrigin::Auto),
        ] {
            reg.add_dir(&dir, &origin, &mut warnings);
        }
        Ok((reg, warnings))
    }

    /// Add every `*.toml` in `dir` (sorted by name for a stable order), stamping `origin`.
    fn add_dir(&mut self, dir: &Path, origin: &DefOrigin, warnings: &mut Vec<String>) {
        let Ok(rd) = std::fs::read_dir(dir) else {
            return;
        };
        let mut files: Vec<_> = rd
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.is_file() && p.extension().is_some_and(|x| x == "toml"))
            .collect();
        files.sort();
        for p in files {
            let text = match std::fs::read_to_string(&p) {
                Ok(t) => t,
                Err(e) => {
                    warnings.push(format!("{}: {e}", p.display()));
                    continue;
                }
            };
            match parse_def(&text) {
                Ok(mut def) => {
                    def.origin = origin.clone();
                    if !self.subsumed(&def) {
                        self.devices.push(def);
                    }
                }
                Err(e) => warnings.push(format!("{}: {e:#}", p.display())),
            }
        }
    }

    /// Does every pid `def` declares already resolve to an existing definition of the same vendor?
    fn subsumed(&self, def: &DeviceDef) -> bool {
        def.product_ids().all(|pid| {
            self.devices
                .iter()
                .any(|d| d.vendor_id == def.vendor_id && d.product_ids().any(|p| p == pid))
        })
    }

    /// Build from already-parsed definitions.
    #[must_use]
    pub fn from_defs(devices: Vec<DeviceDef>) -> Self {
        Registry { devices }
    }

    /// First def owning (`vid`, `pid`).
    #[must_use]
    pub fn find_by_pid(&self, vid: u16, pid: u16) -> Option<&DeviceDef> {
        self.devices
            .iter()
            .find(|d| d.vendor_id == vid && d.product_ids().any(|p| p == pid))
    }

    /// Is any definition covering (`vid`, `pid`) loaded?
    #[must_use]
    pub fn knows_pid(&self, vid: u16, pid: u16) -> bool {
        self.find_by_pid(vid, pid).is_some()
    }

    /// Every def covering (`vid`, `pid`).
    pub fn defs_for_pid(&self, vid: u16, pid: u16) -> impl Iterator<Item = &DeviceDef> {
        self.devices
            .iter()
            .filter(move |d| d.vendor_id == vid && d.product_ids().any(|p| p == pid))
    }

    /// The def whose control pipe `info` is.
    #[must_use]
    pub fn find_for_pipe(&self, info: &HidDeviceInfo) -> Option<&DeviceDef> {
        self.defs_for_pid(info.vid, info.pid)
            .find(|d| matches_control(d, info))
    }

    /// Reorder `infos` so each multi-link device's control pipes come in its declared mode order
    /// (wired first). A dongle enumerates whether or not the mouse is on the other end, so with
    /// the mouse on its cable the dongle pipe is present but dead; the wired link wins.
    pub fn prefer_live_links(&self, infos: &mut Vec<HidDeviceInfo>) {
        let rank = |i: &HidDeviceInfo| -> Option<(u16, usize)> {
            let def = self.find_for_pipe(i)?;
            if def.modes.len() < 2 {
                return None;
            }
            let idx = def.modes.iter().position(|m| m.product_id == i.pid)?;
            Some((def.modes.first()?.product_id, idx))
        };
        let mut groups: BTreeMap<u16, Vec<usize>> = BTreeMap::new();
        for (slot, i) in infos.iter().enumerate() {
            if let Some((group, _)) = rank(i) {
                groups.entry(group).or_default().push(slot);
            }
        }
        let mut order: Vec<usize> = (0..infos.len()).collect();
        for slots in groups.values().filter(|s| s.len() > 1) {
            let mut sorted = slots.clone();
            sorted.sort_by_key(|&s| rank(&infos[s]).map_or(usize::MAX, |(_, idx)| idx));
            for (&slot, &src) in slots.iter().zip(&sorted) {
                order[slot] = src;
            }
        }
        let mut taken: Vec<Option<HidDeviceInfo>> =
            std::mem::take(infos).into_iter().map(Some).collect();
        *infos = order.into_iter().filter_map(|s| taken[s].take()).collect();
    }

    /// The better link that should stand in for `info` when it is a lower-preference link of a
    /// device whose better link is also enumerated. `None` when `info` is already best, or when the
    /// pairing is ambiguous (two units of the same device cannot be matched without a serial read).
    #[must_use]
    pub fn preferred_link_for<'a>(
        &self,
        info: &HidDeviceInfo,
        infos: &'a [HidDeviceInfo],
    ) -> Option<&'a HidDeviceInfo> {
        let def = self.find_for_pipe(info)?;
        if def.modes.len() < 2 {
            return None;
        }
        let rank_of = |pid: u16| def.modes.iter().position(|m| m.product_id == pid);
        let mine = rank_of(info.pid)?;
        let mut links: BTreeMap<u16, BTreeSet<String>> = BTreeMap::new();
        for i in infos {
            if rank_of(i.pid).is_some() && self.find_for_pipe(i).is_some_and(|d| d.name == def.name)
            {
                links.entry(i.pid).or_default().insert(i.instance());
            }
        }
        if links.values().any(|units| units.len() > 1) {
            return None;
        }
        let best = links.keys().copied().min_by_key(|&pid| rank_of(pid))?;
        if rank_of(best)? >= mine {
            return None;
        }
        infos
            .iter()
            .find(|i| i.pid == best && self.find_for_pipe(i).is_some_and(|d| d.name == def.name))
    }

    /// Every recognized device currently on the bus, best link first, one entry per
    /// (physical unit, pid). A lower-preference link whose better link is also present is dropped.
    pub fn connected(&self) -> Result<Vec<Connected<'_>>> {
        let mut infos = n2_transport::enumerate().context("enumerating HID devices")?;
        self.prefer_live_links(&mut infos);
        let mut seen = BTreeSet::new();
        let defs: Vec<Option<&DeviceDef>> = infos
            .iter()
            .map(|i| {
                let def = self.find_for_pipe(i)?;
                (self.preferred_link_for(i, &infos).is_none() && seen.insert((i.pid, i.instance())))
                    .then_some(def)
            })
            .collect();
        Ok(infos
            .into_iter()
            .zip(defs)
            .filter_map(|(info, def)| Some(Connected { def: def?, info }))
            .collect())
    }

    /// Razer control pipes on the bus whose pid no definition owns: one `(pipe, display name)` per
    /// pid, in enumeration order. The name is the HID product string, or `Razer device <pid>`.
    pub fn unknown(&self) -> Result<Vec<(HidDeviceInfo, String)>> {
        let infos = n2_transport::enumerate().context("enumerating HID devices")?;
        let mut out: Vec<(HidDeviceInfo, String)> = Vec::new();
        for i in infos {
            if !is_razer_control_pipe(&i) || self.knows_pid(i.vid, i.pid) {
                continue;
            }
            if out.iter().any(|(j, _)| j.pid == i.pid) {
                continue;
            }
            let name = if i.product.is_empty() {
                format!("Razer device {:04x}", i.pid)
            } else {
                i.product.clone()
            };
            out.push((i, name));
        }
        Ok(out)
    }

    /// Connected devices (optionally only `pid`) whose definition satisfies `need`.
    pub fn candidates(&self, pid: Option<u16>, need: Need) -> Result<Vec<Connected<'_>>> {
        Ok(self
            .connected()?
            .into_iter()
            .filter(|c| pid.is_none_or(|p| c.info.pid == p) && need.holds(c.def))
            .collect())
    }

    /// Resolve exactly one device for a command and open it: THE device-selection rule.
    ///
    /// Reads take the first match (best link first). Writes refuse to guess: with several matches
    /// and no `pid` they stop and list them. Nothing matching is an error that says whether an
    /// unknown (adoptable) device is there instead.
    pub fn resolve(&self, pid: Option<u16>, need: Need, intent: Intent) -> Result<Device> {
        let found = self.candidates(pid, need)?;
        match found.as_slice() {
            [] => Err(self.none_found(pid, &need.label())),
            [one] => one.open(),
            many if intent == Intent::Write => {
                let list: Vec<String> = many
                    .iter()
                    .map(|c| format!("{} {:04x}", c.def.name, c.info.pid))
                    .collect();
                bail!(ErrorKind::Ambiguous.error(format!(
                    "several devices match ({}); pass --pid to choose",
                    list.join(", ")
                )))
            }
            [first, ..] => first.open(),
        }
    }

    /// Resolve any one connected recognised device (for `info`), also returning its 1-based
    /// position and how many devices are connected.
    pub fn resolve_any(&self, pid: Option<u16>) -> Result<(Device, usize, usize)> {
        let all = self.connected()?;
        let total = all.len();
        if total == 0 {
            return Err(self.none_found(None, "any command"));
        }
        let idx = match pid {
            Some(p) => match all.iter().position(|c| c.info.pid == p) {
                Some(i) => i,
                None => bail!(ErrorKind::NoMatch.error(format!(
                    "no connected device has pid {p:04x} (see `neuron2 list`)"
                ))),
            },
            None => 0,
        };
        Ok((all[idx].open()?, idx + 1, total))
    }

    fn none_found(&self, pid: Option<u16>, what: &str) -> anyhow::Error {
        if let Ok(u) = self.unknown()
            && let Some((i, name)) = u.iter().find(|(i, _)| pid.is_none_or(|p| i.pid == p))
        {
            return ErrorKind::UnknownDevice
                .error(format!("{name} (pid {:04x}) is not known yet", i.pid))
                .into();
        }
        match pid {
            Some(p) => ErrorKind::NoMatch
                .error(format!(
                    "no connected device with pid {p:04x} supports {what}"
                ))
                .into(),
            None => ErrorKind::NotConnected
                .error(format!(
                    "no recognized Razer device connected that supports {what}"
                ))
                .into(),
        }
    }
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
    /// Does `def` satisfy it?
    #[must_use]
    pub fn holds(self, def: &DeviceDef) -> bool {
        match self {
            Need::Cap(c) => def.supports(c),
            Need::AnyOf(cs) => cs.iter().any(|c| def.supports(*c)),
        }
    }

    /// The capability label(s), for "no device supports ..." messages.
    #[must_use]
    pub fn label(self) -> Cow<'static, str> {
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
#[derive(Clone, Copy, PartialEq)]
pub enum Intent {
    Read,
    Write,
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use n2_data::{Capability, LightingProtocol};
    use n2_fs::RunDirPin;
    use n2_testkit::MockDevice;
    use std::sync::Arc;

    fn info(pid: u16, path: &str) -> HidDeviceInfo {
        HidDeviceInfo {
            vid: 0x1532,
            pid,
            usage_page: 1,
            usage: 2,
            feature_len: 91,
            input_len: 0,
            output_len: 0,
            path: n2_transport::DevicePath::from_native(path),
            product: String::new(),
        }
    }

    #[test]
    fn builtins_parse_and_describe_the_two_known_devices() {
        let reg = Registry::builtin().unwrap();
        assert_eq!(reg.devices.len(), 2);
        let naga = reg.find_by_pid(0x1532, 0xA8).unwrap();
        assert_eq!(naga.name, "Razer Naga V2 Pro");
        assert_eq!(
            naga.product_ids().collect::<Vec<_>>(),
            vec![0xA7, 0xA8, 0xA9]
        );
        for cap in [
            Capability::Dpi,
            Capability::SetDpi,
            Capability::SetDpiStages,
            Capability::SetPolling,
            Capability::SetPolling2,
            Capability::SetBrightness,
            Capability::ButtonFunction,
            Capability::Lighting,
        ] {
            assert!(naga.supports(cap), "{cap:?}");
        }
        assert_eq!(
            naga.lighting.as_ref().unwrap().protocol,
            LightingProtocol::Matrix
        );
        assert_eq!(naga.buttons.len(), 18);
        let widow = reg.find_by_pid(0x1532, 0x221).unwrap();
        assert!(
            widow.supports(Capability::SetBrightness),
            "via the lighting block"
        );
        assert!(!widow.supports(Capability::SetDpi));
        assert_eq!(widow.lighting.as_ref().unwrap().led_count(), 132);
        assert!(reg.find_by_pid(0x046D, 0xA7).is_none(), "vendor matters");
    }

    #[test]
    fn builtin_defs_carry_no_out_of_scope_commands() {
        let reg = Registry::builtin().unwrap();
        for d in &reg.devices {
            for gone in [
                "set_scroll_stage",
                "scroll_stage",
                "game_mode",
                "set_game_mode",
            ] {
                assert!(!d.has_command(gone), "{} still has {gone}", d.name);
            }
        }
    }

    #[test]
    fn builtin_setter_commands_agree_with_the_ledger() {
        // Not circular: the TOML is hardware-derived data, the ledger is the code-side table.
        let reg = Registry::builtin().unwrap();
        for d in &reg.devices {
            for (name, c) in &d.commands {
                // (the legacy 0x03 brightness is a different era's spelling of the same name)
                let legacy_alias = name == "brightness" && c.class == 0x03;
                if let Some(op) = n2_data::ledger::by_name(name).filter(|_| !legacy_alias) {
                    assert_eq!((c.class, c.id), (op.class, op.id), "{}::{name}", d.name);
                }
            }
        }
    }

    #[test]
    fn find_for_pipe_requires_the_control_triple() {
        let reg = Registry::builtin().unwrap();
        assert!(reg.find_for_pipe(&info(0xA7, "x")).is_some());
        let mut other = info(0xA7, "x");
        other.usage_page = 0x000C;
        assert!(reg.find_for_pipe(&other).is_none());
        let mut short = info(0xA7, "x");
        short.feature_len = 64;
        assert!(reg.find_for_pipe(&short).is_none());
    }

    #[test]
    fn validation_rejects_foreign_vendor_wrong_pipe_and_oversize() {
        let good = include_str!("../devices/razer-naga-v2-pro.toml");
        assert!(parse_def(good).is_ok());
        let foreign = good.replace("vendor_id = 0x1532", "vendor_id = 0x046D");
        assert!(
            parse_def(&foreign)
                .unwrap_err()
                .to_string()
                .contains("not Razer")
        );
        let wrong_pipe = good.replace("feature_report_len = 91", "feature_report_len = 20");
        assert!(
            parse_def(&wrong_pipe)
                .unwrap_err()
                .to_string()
                .contains("feature report length")
        );
        let oversize = good.replace(
            "[commands.serial]\nclass = 0x00\nid = 0x82\nsize = 0x16",
            "[commands.serial]\nclass = 0x00\nid = 0x82\nsize = 0x60",
        );
        assert_ne!(oversize, good);
        assert!(
            parse_def(&oversize)
                .unwrap_err()
                .to_string()
                .contains("does not fit")
        );
        let six_slots = good.replace("onboard_profiles = 5", "onboard_profiles = 6");
        assert_ne!(six_slots, good);
        assert!(
            parse_def(&six_slots)
                .unwrap_err()
                .to_string()
                .contains("at most 5 onboard slots")
        );
        assert!(parse_def("name = ").is_err());
    }

    #[test]
    fn prefer_live_links_puts_the_wired_pipe_before_the_dongle() {
        let reg = Registry::builtin().unwrap();
        let mut infos = vec![
            info(0xA8, "dongle"),
            info(0x221, "kbd"),
            info(0xA7, "wired"),
        ];
        reg.prefer_live_links(&mut infos);
        let pids: Vec<u16> = infos.iter().map(|i| i.pid).collect();
        assert_eq!(
            pids,
            vec![0xA7, 0x221, 0xA8],
            "wired takes the dongle's slot, the keyboard stays"
        );
        let dongle = info(0xA8, "dongle");
        let best = reg.preferred_link_for(&dongle, &infos).unwrap();
        assert_eq!(best.pid, 0xA7);
        assert!(
            reg.preferred_link_for(&infos[0], &infos).is_none(),
            "already the best link"
        );
    }

    #[test]
    fn two_units_of_one_device_are_never_collapsed() {
        let reg = Registry::builtin().unwrap();
        let a = info(0xA7, r"\\?\hid#vid_1532&pid_00a7&mi_00#unit-a#{x}");
        let b = info(0xA7, r"\\?\hid#vid_1532&pid_00a7&mi_00#unit-b#{x}");
        let dongle = info(0xA8, r"\\?\hid#vid_1532&pid_00a8&mi_00#unit-c#{x}");
        let infos = [a, b, dongle.clone()];
        assert!(
            reg.preferred_link_for(&dongle, &infos).is_none(),
            "ambiguous pairing"
        );
    }

    #[test]
    fn user_dirs_load_in_trust_order_with_origin_and_subsumption() {
        let _l = n2_testkit::lock();
        let tmp = n2_testkit::TempDir::new("load");
        let root = tmp.path().to_path_buf();
        let _pin = RunDirPin::to(&root);
        let auto = root.join("devices").join("auto");
        std::fs::create_dir_all(&auto).unwrap();
        // curated: a new pid; auto: one shadowed by a builtin (A7) and one brand new.
        let tpl = |name: &str, pid: &str| {
            format!(
                "name = \"{name}\"\ncodename = \"c\"\nvendor_id = 0x1532\ntransaction_id = 0x1F\n\
                 [[modes]]\nname = \"wired\"\nproduct_id = {pid}\n\
                 [control_interface]\nusage_page = 1\nusage = 2\nfeature_report_len = 91\n\
                 [commands.firmware_version]\nclass = 0\nid = 0x81\nsize = 2\n"
            )
        };
        std::fs::write(
            root.join("devices").join("mine.toml"),
            tpl("Mine", "0x0099"),
        )
        .unwrap();
        std::fs::write(auto.join("razer-00a7.toml"), tpl("Shadowed", "0x00A7")).unwrap();
        std::fs::write(auto.join("razer-0077.toml"), tpl("Fresh", "0x0077")).unwrap();
        std::fs::write(auto.join("razer-bad.toml"), "this is = not [valid").unwrap();
        let (reg, warnings) = Registry::load_with_warnings().unwrap();
        let names: Vec<&str> = reg.devices.iter().map(|d| d.name.as_str()).collect();
        assert_eq!(
            names,
            vec![
                "Razer Naga V2 Pro",
                "Razer BlackWidow Chroma V2",
                "Mine",
                "Fresh"
            ]
        );
        assert_eq!(
            reg.find_by_pid(0x1532, 0x99).unwrap().origin,
            DefOrigin::Curated
        );
        assert_eq!(
            reg.find_by_pid(0x1532, 0x77).unwrap().origin,
            DefOrigin::Auto
        );
        assert_eq!(
            reg.find_by_pid(0x1532, 0xA7).unwrap().origin,
            DefOrigin::Builtin
        );
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(warnings[0].contains("razer-bad.toml"));
        assert_eq!(Registry::load().unwrap().devices.len(), 4);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn connected_resolves_the_bus_and_collapses_a_dead_dongle() {
        let _l = n2_testkit::lock();
        let wired = Arc::new(MockDevice::razer(0xA7, "Naga"));
        let dongle = Arc::new(MockDevice::razer(0xA8, "Naga"));
        let kbd = Arc::new(MockDevice::razer(0x221, "Kbd"));
        let stranger = Arc::new(MockDevice::razer(0x7777, "Unknown"));
        let _g = n2_testkit::bus(&[dongle, stranger, kbd, wired]);
        let reg = Registry::builtin().unwrap();
        let found = reg.connected().unwrap();
        let summary: Vec<(u16, Option<&str>)> =
            found.iter().map(|c| (c.info.pid, c.mode_name())).collect();
        // One unit per pid, so the dead dongle pipe collapses into the cable; the unknown pid is
        // not ours; order is the enumeration order with the wired link in the dongle's slot.
        assert_eq!(summary, vec![(0xA7, Some("wired")), (0x221, Some("wired"))]);
        let unknown: Vec<(u16, String)> = reg
            .unknown()
            .unwrap()
            .into_iter()
            .map(|(i, n)| (i.pid, n))
            .collect();
        assert_eq!(unknown, vec![(0x7777, "Unknown".to_string())]);
        let d = reg
            .resolve(None, Need::Cap(Capability::SetDpi), Intent::Write)
            .unwrap();
        assert_eq!(d.pid, 0xA7);
        let k = reg
            .resolve(None, Need::Cap(Capability::Lighting), Intent::Read)
            .unwrap();
        assert_eq!(k.pid, 0xA7, "a read takes the first match");
        assert!(
            reg.resolve(None, Need::Cap(Capability::Lighting), Intent::Write)
                .unwrap_err()
                .to_string()
                .contains("several devices match"),
            "a write refuses to guess"
        );
        let k = reg
            .resolve(Some(0x221), Need::Cap(Capability::Lighting), Intent::Write)
            .unwrap();
        assert_eq!(k.pid, 0x221);
        assert!(
            reg.resolve(Some(0x221), Need::Cap(Capability::SetDpi), Intent::Read)
                .unwrap_err()
                .to_string()
                .contains("no connected device with pid 0221 supports DPI (set)")
        );
        let (any, pos, total) = reg.resolve_any(Some(0x221)).unwrap();
        assert_eq!((any.pid, pos, total), (0x221, 2, 2));
        assert!(reg.resolve_any(Some(0x99)).is_err());
    }

    #[test]
    fn an_unknown_device_is_named_when_nothing_matches() {
        let _l = n2_testkit::lock();
        let _g = n2_testkit::bus(&[Arc::new(MockDevice::razer(0x1234, "Mystery Mouse"))]);
        let e = Registry::builtin()
            .unwrap()
            .resolve(None, Need::Cap(Capability::Dpi), Intent::Read)
            .unwrap_err();
        assert!(
            e.to_string()
                .contains("Mystery Mouse (pid 1234) is not known yet"),
            "{e}"
        );
        assert_eq!(n2_data::kind_of(&e), Some(ErrorKind::UnknownDevice));
    }

    #[test]
    fn an_empty_bus_is_an_empty_list() {
        let _l = n2_testkit::lock();
        let _g = n2_transport::deny_hardware();
        assert!(Registry::builtin().unwrap().connected().unwrap().is_empty());
        let e = Registry::builtin()
            .unwrap()
            .resolve(None, Need::Cap(Capability::Dpi), Intent::Read)
            .unwrap_err();
        assert!(
            e.to_string()
                .contains("no recognized Razer device connected that supports DPI (read)"),
            "{e}"
        );
        assert_eq!(n2_data::kind_of(&e), Some(ErrorKind::NotConnected));
    }
}
