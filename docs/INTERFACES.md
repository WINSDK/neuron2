# neuron2 frozen interfaces

8 crates, dependencies strictly downward:

```
n2-data -> n2-fs -> n2-wire -> n2-transport -> n2-device (incl. writes) -> n2-settings -> n2-cli
n2-testkit (dev-dependency only; depends on n2-data, n2-wire, n2-transport[mock])
```

There is no `n2-cli-support`: `--json` output helpers and error-tip handling are modules inside `n2-cli`.

## Workspace rules

- **Edition 2024** everywhere (`[workspace.package] edition = "2024"`, `rust-version = "1.85"`, toolchain 1.96.0).
  2024 specifics: `unsafe extern "..." { }` blocks, `unsafe {}` blocks inside `unsafe fn` bodies
  (`unsafe_op_in_unsafe_fn`), `std::env::set_var/remove_var` are `unsafe` (do not mutate env in tests -
  use `n2_fs::RunDirPin` and injectable lookups), `gen` is a reserved keyword, tail-expression
  temporaries drop before locals.
- Lints are workspace-wide (`[lints] workspace = true`): `unwrap_used`, `expect_used`, `panic`,
  `todo`, `unimplemented` are denied. Test modules start with
  `#[cfg(test)] #[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)] mod tests`.
  `cargo clippy --workspace --all-targets` is currently clean; keep it so.
- `panic = "unwind"` in all release profiles.
- No license headers on source files (project decision); do not add or port them.
- Third-party deps: serde, serde_json, toml (parse+display), windows-sys (cfg windows only,
  n2-fs, n2-transport and n2-cli), libc (Linux hidraw only, in n2-transport). Add nothing else.
- Tests never touch hardware: n2-transport denies hardware under `cfg(test)`; downstream crates get the
  same by dev-depending on `n2-testkit` and installing a bus with `n2_testkit::lock()` + `bus(..)`.
  Downstream test crates compile n2-transport WITHOUT `cfg(test)`, so call
  `n2_transport::deny_hardware()` if a test could otherwise reach `enumerate()` without a bus.
- Cross-check Linux from Windows: `cargo check --workspace --all-targets --target x86_64-unknown-linux-gnu`.

## Errors

All crates use the third-party `anyhow` crate (`anyhow::{Result, Context, bail, ensure, anyhow}`).
Errors a caller must tell apart carry a kind (REFACTOR_PLAN D1): `n2_data::error::{ErrorKind, Subject,
KindError, kind_of}`. A producer raises `bail!(ErrorKind::Paused.error(msg))`, `ensure!(ok,
ErrorKind::VerifyFailed.error(format!(..)))` or adds a kinded `.with_context(|| kind.error(..))`
layer; the text is the message alone, so output is unchanged. `kind_of(&anyhow::Error)` returns the
OUTERMOST kinded layer (so `'x' is not a bind output` wins over the inner `unknown key`). Kinds:
`Paused, VerifyFailed, Unsupported, NotConnected, NoMatch, UnknownDevice, Ambiguous, Unverified,
NotFound(Subject), BadInput(Subject)`, `Subject = Profile|Look|Key|Output|Button|Colour|DpiStages|PollingRate`.
CLI tips (`tips::tip_for_kind`) and tests match on the kind, never on wording. The one exception is
OS text we do not own: an `std::io::Error` of kind `PermissionDenied` in the chain gets the
platform access tip. `bindings::ApplyOutcome::failed` keeps `anyhow::Error`s (not strings) so a
kind survives a bulk write.

## n2-data (implemented; pure models, serde only)

`Capability` (14 variants, `ALL`, `ops()`, `required_commands()`, `requires_lighting()`, `label()`),
`Store { Volatile, Persist }` (`byte()`, `from_persist`, `is_persist`; "plane" in docs), `ButtonSlot { Direct, Onboard(1..=5) }`
(`byte()`, `from_byte`, `is_onboard`, `MAX_ONBOARD = 5`, `Display` = `live profile` / `onboard slot N`; the button-function profile
a record is read from AND written to, D2/C1), `DpiStage { x, y }`
(`symmetric`), `Rgb` (`new/scale/from_hex/to_hex`, `BLACK/WHITE`), and the device definition model
deserialized from `devices/*.toml`: `DeviceDef`, `CommandSpec`, `Mode`, `ControlInterface`,
`DefOrigin`, `Custody`, `ButtonSpec`, `LightingDef`, `LightingProtocol`.
`DeviceDef` queries: `product_ids`, `owned_event_pids`, `mode_for`, `command`, `has_command`,
`matches_control_parts(usage_page, usage, feature_len)`, `supports(Capability)`, `capabilities()`,
`is_operable`, `side_plate_label`, `button(id)`, `has_button_slot(ButtonSlot)` (Direct always; `Onboard(n)` iff
`1 <= n <= onboard_profiles`). `onboard_profiles: u8` (TOML root key, default 0 = none declared, `validate_def` rejects > 5)
is how many onboard button-profile slots the firmware has; the Naga declares 5.
`ledger` (moved from n2-wire, D6): every opcode as `const X: Op { name, class, id, size, confidence }` - the name is the
definition's command name (`FIRMWARE_VERSION, SERIAL, DEVICE_MODE_GET/SET, POLLING_GET/SET, POLLING2_GET/SET, DPI_GET/SET,
DPI_STAGES_GET, DPI_STAGES_ACTIVE_GET, DPI_STAGES_SET, BUTTON_FUNCTION_SET/GET, BUTTON_TABLE_GET, BRIGHTNESS_GET/SET,
BATTERY_LEVEL, CHARGING_STATUS, STORAGE_*, ONBOARD_PROFILE_GET`), `ALL`, `by_name`, `MODE_NORMAL=0`, `MODE_DRIVER=3`.
`BUTTON_TABLE_GET` (02/84) and `ONBOARD_PROFILE_GET` (05/84, the active onboard slot; read only) are only `Documented`, not
hardware-confirmed. `BUTTON_ONBOARD_WRITE: Confidence` (`Documented`) records how far an onboard-slot button write (02/0C with
profile byte 1..=5) is proven: read-back verified by the gate, replug survival documented upstream but not confirmed by this
project; the CLI says so while it is not `Proven`. `Capability::ops() -> &[Op]` keys it by capability: the ONE table behind
`required_commands()` (derived: the ops' names), `DeviceDef::supports` and the gate's `require(cap)` (supports + every op
defined with exactly the ledger opcode).
Dropped from the original: `dialect`, `events`/`EventMap`, `side_plate_binds` (unknown TOML keys are
ignored by serde, so old files still load). Scroll-stage and game-mode capabilities are out of scope.
If you need another shared pure type, ask for it in n2-data rather than creating a cross-dependency.

## n2-fs (implemented)

- `paths`: `data_dir() -> Option<PathBuf>` (`%LOCALAPPDATA%\neuron2`, `$XDG_DATA_HOME|~/.local/share/neuron2`),
  `data_dir_from(env_fn)`, `run_root()` (order: `RunDirPin` > `NEURON2_RUN_DIR` > exe dir if `portable.flag`
  or cargo scratch dir (`deps`, `examples`, ...) > `data_dir()`), `RunDirPin::to(&Path)` (RAII, nests, no env
  mutation; serialize pinning tests on your own lock), layout fns `profiles_dir() devices_dir()
  devices_auto_dir() looks_dir() backups_dir() active_profile_path()`, `ensure_dir(&Path)`.
- `names`: `RESERVED_DEVICE_NAMES`, `is_reserved(stem)`, `is_strict_stem(name, max_len)` (shared by every store, D3).
- `atomic_write(&Path, &[u8]) -> io::Result<()>`: temp+fsync+rename, `ReplaceFileW` on Windows over an existing
  file. Does not create parent directories.
- `backup_degraded(&Path, &[u8])`, `bad_path(path, slot)` (in `atomic`, re-exported at the root): keep a damaged
  file's bytes in `<file>.bad`, `.bad.1`..`.bad.8` (never overwriting a different copy) before anything can save over
  them; `ProfileStore::load` uses it. The `SalvageLoad` trait and the `salvage_*` helpers were deleted (no production
  implementor; REFACTOR_PLAN S4), and with them n2-fs's serde/toml (and unused anyhow) dependencies.

## n2-wire (implemented)

`REPORT_LEN=90, BUF_LEN=91, ARGS_LEN=80`, `Status {New,Busy,Success,Fail,Timeout,Unsupported,Other(u8)}`,
`Report { status, transaction_id, data_size, class, id, args:[u8;80] }` with `command(tx,class,id,size)`,
`with_args(tx,class,id,size,&[u8])`, `to_buf() -> [u8;91]` (CRC filled), `from_buf(&[u8;91])`, `status()`;
`crc(&[u8;91])`, `reply_status(&[u8], class, id) -> Option<Status>` (echo filter),
`razer_reply_status(&[u8;91], tx, class, id) -> Option<Status>` (validates report id, tx, size, CRC, reserved byte;
USE THIS for razer replies). The protocol ledger moved to `n2_data::ledger` (REFACTOR_PLAN D6).
`hex::{to_hex (lowercase, contiguous), to_hex_spaced (uppercase, spaced; diagnostics), from_hex -> Option<Vec<u8>>}` (encoders take
`impl AsRef<[u8]>`; `ButtonRecord: AsRef<[u8]>`): the one
hex codec (REFACTOR_PLAN D4).

## n2-transport (implemented)

```rust
pub struct DevicePath;                 // opaque; DevicePath::from_native(&str) (any platform); as_os_str()
pub struct HidDeviceInfo { vid, pid, usage_page, usage, feature_len, input_len, output_len, path, product } // Clone
impl HidDeviceInfo { fn instance(&self) -> String }   // per-physical-unit identity
pub fn path_instance(&str) -> String;
pub trait Transport {                   // feature reports only; NOT Send
    fn set_feature(&self, buf: &[u8]) -> Result<()>;
    fn get_feature(&self, buf: &mut [u8]) -> Result<usize>;      // REAL byte count; reject short frames
    fn wire_lock(&self) -> Option<Arc<WireLock>> { None }
}
pub struct WireLock; impl WireLock { fn new_local(); fn acquire(&self) -> WireGuard<'_> } // !Send guard
pub trait Backend: Send + Sync { fn enumerate(&self); fn open_path(&self, &DevicePath); }
pub fn enumerate() -> Result<Vec<HidDeviceInfo>>;
pub fn open_path(&DevicePath) -> Result<Box<dyn Transport>>;
// feature "mock" (always under cfg(test)):
pub fn install_backend(Arc<dyn Backend>) -> BackendGuard; pub fn allow_real_hardware(); pub fn deny_hardware();
pub mod mock { trait Phantom { info(), open() }; MockBackend::new().with(Arc<dyn Phantom>).install(); test_lock() }
pub mod hid_descriptor { fn parse(&[u8]) -> Vec<CollectionCaps> }
```
The conversation owner (Device exec) must hold `transport.wire_lock().map(|l| l.acquire())` across ONE
SetFeature -> GetFeature(s) pair. Dropped from the original: output/input report surface, `InputReader`, research.
Windows opens at access 0; Linux needs read/write on `/dev/hidrawN` (udev rule) to open, enumeration needs none.
Wire lock names: `Local\neuron2-wire-<fnv>` (Windows), `$XDG_RUNTIME_DIR/neuron2/wire-<fnv>.lock` (Linux).

## n2-testkit (implemented)

`lock()` (serialize policy-touching tests), `bus(&[Arc<MockDevice>]) -> BackendGuard`,
`MockDevice::razer(pid, product)` + builders `answering(class,id,&args)`, `refusing(class,id,status)`,
`parroting()`, `stateful(set:(c,i), get:(c,i))` (a write becomes visible to the getter: use for read-back verify),
`faulting(Fault)`, runtime `inject(Fault)`, `unplug()`, inspection `log()`, `asked()`, `args_sent(class,id)`,
`handle()` (a `Transport`). `Fault::{Silence, CrossTalk, Garbage(Vec<u8>), CrcCorrupt, ShortRead(n), Yank, Blip, Pass}` (`Pass`
serves one conversation normally, to aim a later fault at the Nth). Button registers are keyed `[profile, button, shift]`, so the
live profile and each onboard slot are independent; `naga_phantom()` answers `05/84` with `NAGA_ACTIVE_SLOT` (1).
Shared fixtures (REFACTOR_PLAN D5): `TempDir::new(tag)` (`path()`, removed on drop), `on_drop(|| ..) -> OnDrop` (e.g. un-pause
writes even on panic), `naga_phantom()` / `naga()` (pid 0xA7, every writable register a stateful set/get pair built from the
ledger, plus the matrix effect and custom-frame row). n2-device has `PollPolicy::TEST` (1 ms x 24, re-arm 12) for phantoms.
(`Tape`/`Recorder`/`TapePlayer` and `Rng` were deleted: nothing outside their own tests used them; REFACTOR_PLAN S5.)
Typical test: `let _l = n2_testkit::lock(); let dev = Arc::new(MockDevice::razer(0xA7,"x").answering(..)); let _g = n2_testkit::bus(&[dev.clone()]);`
The phantom's reply is a valid framed `razer_report` echoing tx/class/id/size, status 2 (or the scripted status);
unknown opcodes answer status 5 (unsupported).

## n2-device (incl. `writes`)

### n2-device

```rust
pub const RAZER_VID: u16 = 0x1532; pub const RAZER_FEATURE_LEN: u16 = 91;
pub fn is_razer_control_pipe(&HidDeviceInfo) -> bool;   // vid == RAZER_VID && feature_len == 91: the one spelling (D9)
// n2-data types are NOT re-exported: import DeviceDef, Capability, Store, Rgb, ... from n2_data (S2).
pub struct Registry { pub devices: Vec<DeviceDef> }
impl Registry {
    fn load() -> Result<Self>;                          // builtins, then <run root>/devices, then devices/auto (trust order)
    fn load_with_warnings() -> Result<(Self, Vec<String>)>;   // + one warning per skipped/invalid user file
    fn builtin() -> Result<Self>;  fn from_defs(Vec<DeviceDef>) -> Self;
    fn find_by_pid(vid, pid); fn knows_pid(vid, pid); fn defs_for_pid(vid, pid); fn find_for_pipe(&HidDeviceInfo);
    fn prefer_live_links(&self, &mut Vec<HidDeviceInfo>); fn preferred_link_for(&self, &HidDeviceInfo, &[HidDeviceInfo]);
    fn connected(&self) -> Result<Vec<Connected<'_>>>;      // recognized devices on the bus, one per (unit, pid), dead dongle links collapsed
    fn unknown(&self) -> Result<Vec<(HidDeviceInfo, String)>>;   // Razer control pipes no def owns, one per pid, with a display name
    fn candidates(&self, pid: Option<u16>, Need) -> Result<Vec<Connected<'_>>>;
    fn resolve(&self, pid: Option<u16>, Need, Intent) -> Result<Device>;   // THE device-selection rule: reads take the first
                                                       // match, writes refuse ambiguity ("several devices match ... --pid")
    fn resolve_any(&self, pid: Option<u16>) -> Result<(Device, usize /*1-based pos*/, usize /*total*/)>;
}
pub enum Need { Cap(Capability), AnyOf(&'static [Capability]) }   // holds(&DeviceDef), label()
pub enum Intent { Read, Write }
pub struct Connected<'r> { pub def: &'r DeviceDef, pub info: HidDeviceInfo }   // borrows the registry def; .open() -> Result<Device>, .mode_name()
pub fn parse_def(&str) -> Result<DeviceDef>;  pub fn validate_def(&DeviceDef) -> Result<()>;  pub fn builtin_def("naga"|"blackwidow")
pub struct Device { pub def, pub pid, pub unit: String, .. }   // Debug
impl Device {
    fn with_transport(def, pid, Box<dyn Transport>) -> Self;  fn open_path(def, pid, &DevicePath) -> Result<Self>;
    fn open(def, pid) -> Result<Self>;  fn with_poll(self, PollPolicy) -> Self;
    fn exec(&CommandSpec) / exec_dynamic(class,id,size,&args) / exec_dynamic_tx(tx,..) / run(name) / run_args(name,&args)
        -> Result<[u8; 80]>;          // READS ONLY: a setter opcode (id high bit clear) is refused with an error
    fn knows_setter(class, id) -> bool;
    pub(crate) fn exec_setter(&SetterCall<'_>) -> Result<[u8; 80]>;   // crate-private: only `writes::WriteGate` calls it; admits
                                                       // ledger setters + the def's [lighting] commands, nothing else
}
pub struct PollPolicy { interval, polls, rearm_every }  // DEFAULT = 10 ms x 60, re-arm every 12th; PROBE; fine(polls)
pub mod read {   // typed getters, all `fn f(&Device) -> Result<..>`
    firmware, serial, battery_percent, charging, battery -> (pct, charging), device_mode, dpi, dpi_in(dev, Store),
    dpi_stages(dev, Store) -> DpiTable{active, stages} (04/86 only), polling_rate (hi-res, else legacy), brightness_percent_in(dev, Store),
    polling_hz, polling_hz_hires -> Option<u32>, brightness_percent, storage -> Storage, button_table -> Vec<u8>,
    button_function(dev, ButtonSlot, button, hypershift) -> ButtonRecord;  decode_dpi_table(&[u8]); polling2_code_to_hz(u8);
    onboard_profile(dev) -> ButtonSlot          // 05/84, checked against the declared slots (never clamped)
    button_persist_slot(dev) -> ButtonSlot      // where Persist buttons go: the active onboard slot when the def has
                                                // `onboard_profile`, else Onboard(1); Unsupported when no slots are declared
                                                // or the active slot is unreadable (no guessing)
    consts DPI_STAGES_SIZE, DPI_STAGE_STRIDE, MAX_DPI_STAGES (=5);  struct ButtonRecord(pub [u8; 7])  // also at the crate root
}
pub mod synth {  // autoprobe: synthesize a DeviceDef from an unknown Razer pipe
    synthesize(&dyn Transport, &SynthCtx) -> Option<Synthesis>;  SynthCtx::from_info(&HidDeviceInfo);  emit_toml(&Synthesis) -> String;
    adopt_unknown(&Registry) -> Result<Adoption{adopted, skipped}>  // writes devices/auto/razer-<pid>.toml, never clobbers
    unknown_present(&Registry) -> Vec<u16>;  auto_def_path(pid);  stream_wait_for(ms, wireless)
}
```
Built-in defs ship in `crates/n2-device/devices/*.toml` (scroll-stage, game-mode and side-plate-bind sections stripped as out
of scope). `validate_def` rejects non-Razer vendors, non-91-byte control pipes, no pids, and commands that cannot fit a report.

### n2-device::writes (was the n2-writes crate; merged by REFACTOR_PLAN S1)

The setter path is crate-private, so "only the gate issues setters" is a compiler rule (pinned by
`compile_fail` doctests in `writes/mod.rs`), not a source scan. `WriteGate`, `set_writes_paused`
and `writes_paused` are re-exported at the crate root.

```rust
pub fn set_writes_paused(bool); pub fn writes_paused() -> bool;         // process-wide --safe kill switch, re-checked on EVERY write
pub struct WriteGate<'a>;  // not Send (Cell memo), borrows the Device; Drop releases driver custody it took (C2)
impl WriteGate {
    fn new(&Device) -> Result<Self>;  fn device(&self) -> &Device;       // new() touches no hardware
    fn set_dpi(x, y, Store) -> Result<()>;                               // 100..=45000 per axis
    fn set_dpi_stages(&[DpiStage], active: u8, Store) -> Result<()>;     // 1..=5 stages, active 0-based (clamped); needs the 04/86 getter
    fn set_polling_hz(u32) -> Result<u32>;                               // exact tiers only: 125/250/500/1000; 2000/4000/8000 on hi-res devices;
                                                                         // returns the rate read back from the getter it wrote through
    fn set_brightness(pct: u8 /*0..=100, >100 is an error*/, Store) -> Result<()>;
    fn button_slots(Store) -> Result<Vec<ButtonSlot>>;                    // Volatile: [Direct]; Persist: [Direct, read::button_persist_slot]
                                                                         // resolved before any write; paused/unsupported refuse with no wire traffic
    fn write_button(button: u8, ButtonRecord, ButtonSlot) -> Result<()>; // exactly that slot (02/0C profile byte), verified by 02/8C on the
                                                                         // same slot; button must be in def.buttons, slot in def.has_button_slot
                                                                         // (else BadInput(Button)); no commit/switch step exists (C1)
    fn set_static_colour(Rgb, Store) -> Result<()>;                      // legacy (BlackWidow) is volatile-only: Persist errors
    fn write_frame(&[Rgb]) -> Result<()>;                                // row-major rows*cols custom frame + display + verify (volatile)
    fn set_device_mode(u8) -> Result<()>; fn release_custody() -> Result<()>;   // verified device-mode switch (0x00 / 0x03)
}
pub mod payload   { check_dpi, dpi_args, build_dpi_stages_payload, active_index, polling_divisor, polling2_code, brightness_level,
                    DPI_MIN/MAX, MAX_DPI_STAGES, LEGACY_POLLING_HZ, HIRES_POLLING_HZ }   // the one home of every range limit (C3)
pub mod lightwire { LightReport, static_report, custom_display_report, row_report, frame_reports }   // pure builders
```
Order of every write: not paused -> custody (device mode per `def.custody`, verified, memoized per gate) -> VOLATILE plane ->
read-back verify on that plane -> (Persist) onboard plane -> verify again. Buttons follow the same order over `button_slots`:
the live direct profile, then the active onboard slot; callers (n2-settings) stop a button at its first failing slot. Setter opcodes must equal the ledger's (a definition cannot
redirect `set_dpi`); capabilities come from `DeviceDef::supports`; a lighting write is refused up front if the def has no
`lighting_state` getter to verify against. Legacy lighting verification is coarse (any non-zero state byte).

## n2-settings (was n2-lighting + n2-bindings + n2-profile; merged by REFACTOR_PLAN S3)

One crate for "saved, user-meaningful settings and their file stores". Modules `look`, `layout`,
`bindings`, `profile`, `store`; the main types are re-exported at the crate root (`Look`, `Applied`,
`KeyLayout`, `BindingSet`, `Button`, `Output`, `MouseButton`, `DpiStep`, `ApplyOutcome`,
`BindChange`, `Profile`, `Loaded`, `Change`, `ApplyOptions`, `ApplyReport`, `name_conflict`,
`LookStore`, `ProfileStore`, `ProfileEntry`, `active`, `set_active`). It writes only through
`n2_device::WriteGate`.

### look / layout

```rust
pub struct Look { pub name: String, pub colour: Option<Rgb>, pub keys: BTreeMap<u16, Rgb> }   // serde: "#rrggbb" strings, keys as "12"
impl Look { fn solid(name, Rgb); fn named(name); fn is_empty(); fn set_key(index, Rgb); fn set_named(&KeyLayout, "W", Rgb) -> Result<()>;
            fn frame(&LightingDef) -> Result<Vec<Rgb>>; fn validate(&DeviceDef) -> Result<()>; fn can_persist_on(&LightingDef) -> bool;
            fn apply(&WriteGate, Store) -> Result<Applied{store: Store}> }   // flat colour => static effect; keys => custom frame
pub struct KeyLayout { name, rows, cols, keys, aliases }   // layouts/*.toml via include_str!; ::all(), ::for_dims(r,c), ::for_lighting(&LightingDef),
                                                          // .cell(name), .led_index(name), .key_names(), .key_at(index)
```
`Look::apply` with `Store::Persist` persists only a pure colour on a matrix-era device; otherwise it applies live and returns
`store: Volatile` (never an error).

### store (one pattern, REFACTOR_PLAN D3)

A store is a struct owning its directory with `new(dir)`, `default_dir()`, `dir()`, `path(name)`, `save`, `load`, `list`,
`delete`. Both stores use `n2_fs::names` (reserved Windows device names, strict stems) and one create-dir + atomic-write helper
(`store::save_file`, also used by `Backup::save_in`). What still differs is deliberate and user-visible:

```rust
pub struct LookStore;    // <run root>/looks/<name>.toml. Names strict: [A-Za-z0-9_-]{1,64}, not reserved (LookStore::valid_name).
                         // load errs on a damaged file; list() -> Result<Vec<String>>; delete -> Result<bool> (Ok(false) = none)
pub struct ProfileStore; // <run root>/profiles/<sanitised>.toml. Names sanitised, matched case-insensitively (file_key); a damaged
                         // file is copied to .bad and reported; old neuron files migrate; list() -> Vec<String>; delete errs when absent;
                         // entries() -> Vec<ProfileEntry::{Ok(Loaded), Broken{name, why}}>; exists(name)
pub fn active() -> Option<String>; pub fn set_active(&str) -> Result<()>;   // <run root>/active-profile
```
`Profile::{save, load, list, delete}` act on the default `ProfileStore`.

### bindings

`Button(u8)` (`FromStr`: decimal/`0x`), `MouseButton`, `DpiStep`, `Output::{Key{mods,usage}, Mouse, Dpi}`
(`Display`/`FromStr` text form `ctrl+shift+s`, `mouse:back`, `dpi:cycle`; `is_hardware_verified()` is true only for `Key`),
`key::{parse_key, format_key, usage_for, name_for}`, `record::{encode, decode, stock, read_record(&Device, ButtonSlot, Button)}`,
`BindingSet { binds }` with `bind/get/len/issues(&DeviceDef)/validate/check_unverified/unverified/diff -> Vec<BindChange>/to_toml/
from_toml/from_value_lossy/apply(&WriteGate, Store, allow_unverified) -> ApplyOutcome/apply_in(&WriteGate, &[ButtonSlot],
allow_unverified)/restore_stock(&WriteGate, Store)/capture(&Device, ButtonSlot)`. `apply`/`restore_stock` write each button to
`gate.button_slots(store)` in order (live, then onboard on Persist), stopping a button at its first failing slot.
`ApplyOutcome { written: Vec<Button>, failed: Vec<(Button, anyhow::Error)>, slots: Vec<ButtonSlot> }` (errors keep their kind;
`slots` is what was targeted, `onboard()` the onboard one) and `slots_label(&[ButtonSlot])` (`live profile + onboard slot 1`) are
what callers report, so a plane is never claimed that was not written.
Persisted form: `[[bind]] button = 5, to = "ctrl+s"` (custom serde; `binds` is still the public field).
Record layout: keyboard `[02,02,mods,usage]` is hardware-confirmed; mouse `[01,01,n]` and DPI `[06,01,n]` (up 1, down 2, cycle 6) are
UNVERIFIED guesses from the documented category table and are refused by `apply` unless `allow_unverified`.

### profile

`Profile { name, dpi, dpi_stages, polling_hz, brightness, look, bindings, persist }` (`store()` maps `persist` to a `Store`) with `new/is_empty/range_issues/
device_gaps(&DeviceDef)/summary/diff(&Profile) -> Vec<Change>/apply(&Device, &ApplyOptions) -> ApplyReport{applied,
skipped, backups: Vec<(ButtonSlot, PathBuf)>, button_slots}`; `migrate::{parse, render}` (`Loaded {profile, warnings}`);
`backup::Backup::{capture(&Device, ButtonSlot, time), save_in, load, list, button_slot, restore(&WriteGate)}` (a backup records its
slot; `restore` writes back into THAT slot only, refusing a slot the device does not declare; files are
`buttons-<pid>-<time>.toml` for the live profile and `...-slot<N>.toml` for onboard slot N); `name_conflict`. A bindings apply
resolves its slots first (a persisted apply on a device without onboard slots skips `bindings` with the reason and writes no
button), backs up each slot, then writes; button lines read `button 64 = ctrl+s (live profile + onboard slot 1)`.
`Profile::capture(&Device, name, Store) -> Loaded` reads DPI/stages/polling/brightness from that plane and buttons from the slot
that plane's writes end in (Volatile: live profile; Persist: `read::button_persist_slot`) (look is not readable; REFACTOR_PLAN C4). Range limits come from `n2_device::writes::payload` (C3). Apply: ranges fail up front,
device gaps/failed writes become `skipped` entries and the rest still go.

## n2-cli layout (D, additive note)

`neuron2` is a thin shell over the crates above; it adds no protocol logic. Modules: `cli` (the hand-written word grammar) and `help` (the verb/modifier vocabulary it checks and `help` renders),
`cmd/{device,dpi,polling,battery,brightness,light,bind,profile,setup}` (one per command group, each
returns an `out::Out` = a sequence of tables), `out` (the table output contract), `table` (the box-drawing renderer), `tips` (the
error `tip:` handler), `spec` (colour/pid/output parsing and the
catalogue), reads go straight to `n2_device::read` (the CLI `reading` module is gone, D7). Device selection is `Registry::resolve` in
n2-device (the CLI's own `session` module was folded into it, REFACTOR_PLAN D10). Command reference: `docs/CLI.md`. Tests drive the real
grammar against a phantom Naga (`testing`, `e2e`).
