# neuron2 refactor plan

Status: EXECUTED except C1 (see "Execution log" at the end for what was done per item, what was
skipped and why). Ranked by value / risk; effort is S (< 1 h), M (half a day), L (a day+).

The workspace was written by four agents working in isolation (A: err/data/fs/wire/transport/testkit,
B: device/writes/lighting, C: bindings/profile, D: cli). Most findings are seams between those
streams: the same fact encoded two or three times, or a facility built in one stream and never
picked up by the next.

## 0. Correctness issues (fix before any restructuring)

| # | Issue | Where | Effort | Risk |
|---|-------|-------|--------|------|
| C1 | **Button `--persist` is volatile but reported as persisted.** `BUTTON_PERSIST_PROVEN` was flipped to `true`, but `WriteGate::write_button` ignores `store` and always writes `DIRECT_PROFILE` (0) and reads back profile 0. `bind set --persist` / `bind clear --persist` then print `"persist": true`, `profile apply --persist` lists `button N = ... (onboard)` in `plan` and `Backup::restore(.., Persist)` claims the same. Either implement the slot write (profile 1..5 argument, verified by reading that slot back) or flip the constant back and make the CLI report `"persist": false` / refuse. Behaviour was deliberately NOT changed in this pass. | n2-writes `lib.rs` (`write_button`), n2-cli `cmd/bind.rs`, n2-profile `apply.rs` | M | med (hardware protocol unproven) |
| C2 | **Driver custody is never released.** `WriteGate::release_custody` exists but nothing calls it; a `Custody::Driver` device (the BlackWidow) is left in driver mode (0x03) after any CLI write, which disables its onboard functions until replug. Release on gate drop (or at the end of each CLI write command) when the gate took custody. | n2-writes, n2-cli | S | low |
| C3 | **Range limits disagree.** DPI: CLI grammar 100..=30000, `n2_writes::payload` 100..=45000, `n2_profile::DPI_MIN/MAX` 100..=45000 (so a profile can hold 40000 that `neuron2 dpi 40000` refuses). Polling tiers are spelled three times (`payload::polling_divisor/polling2_code`, `n2_profile::POLLING_RATES`, `n2_cli::cmd::polling::{LEGACY,HIRES}`); max stages three times (`n2_device::read::MAX_DPI_STAGES`, `n2_profile::MAX_DPI_STAGES`, `n2_cli::cmd::dpi::MAX_STAGES`). One source of truth: export the limits from `n2_writes::payload` (or n2-data) and use them in profile and CLI (clap `value_parser` can take the constants). | n2-writes, n2-profile, n2-cli | S | low |
| C4 | `profile save` / `profile diff` capture reads the **volatile** plane only (`Profile::capture` uses `Store::Volatile` for stages and `read::dpi` for DPI) while the CLI writes default to onboard. A profile saved after `--volatile` experiments captures session state, not what survives a replug. Decide which plane a capture means (probably: honour `persist`, read that plane) and say so in the summary. | n2-profile `capture.rs` | S | low |
| C5 | `read::dpi_stages` falls back to the `dpi_stages` (04/83) command when the def has no `dpi_stages_active` (04/86), but 04/83 is a different table; the gate already refuses to verify against it. The fallback should be removed or documented as "best effort, not the configured list". | n2-device `read.rs` | S | low |
| C6 | `WriteGate::verify_lit` chooses matrix vs legacy verification by `cmd.class == 0x0F` instead of `LightingDef::protocol`; a matrix def with a non-0x0F `lighting_state` getter would get the coarse legacy check. | n2-writes | S | low |

## 1. Crate structure (ranked)

Current graph (normal deps, downward only):

```
n2-data ─┬─ n2-fs ── n2-wire ── n2-transport ── n2-device ── n2-writes ─┬─ n2-lighting ─┐
        │           │                                                              ├─ n2-bindings ─┼─ n2-profile ── n2-cli
        └───────────┴──────────────────────────────────────────────────────────────┘               │
n2-testkit (dev): n2-wire, n2-transport[mock]                                               │
```

Size (lines incl. tests): err 259, data 596, wire 409, fs 715, lighting 699, testkit 826, bindings
1068, writes 1260, profile 1721, transport 2039, device 2151, cli 2859.

| Rank | Change | Why | Effort | Risk |
|------|--------|-----|--------|------|
| S1 | **Merge n2-writes into n2-device** as `n2_device::writes` (keep `n2_writes` as a thin re-export crate for one release if wanted). Make `Device::exec_setter` and `SetterCall` `pub(crate)`. | The single most important invariant ("only the gate issues setters") is currently enforced by a **source-grep test** (`gate_tests::only_the_gate_calls_exec_setter`) because the setter path must be `pub` to cross the crate boundary. Inside one crate it becomes a compiler guarantee and the grep test can go. n2-writes depends on nothing n2-device does not already have, and every dependent of n2-writes also depends on n2-device. Also removes the `pub use n2_device::ButtonRecord` re-export hack. | M | low |
| S2 | **Stop re-exporting n2-data through n2-device** (`pub use n2_data::{...}` in n2-device/lib.rs), or fold n2-data into n2-device. | Today the same type is reachable as `n2_data::DeviceDef` and `n2_device::DeviceDef`, and crates mix both (n2-cli imports `n2_data::Capability` next to `n2_device::DeviceDef`). Every crate that depends on n2-data also depends on n2-device, so the separate crate buys only compile parallelism. Prefer: keep n2-data, delete the re-export, import from one place. | S | low |
| S3 | **Merge n2-lighting + n2-bindings + n2-profile into one `n2-settings` crate** (modules `look`, `layout`, `bindings`, `profile`, `store`). | They form one layer ("saved, user-meaningful settings and their file stores"), each has exactly the same two dependents (n2-profile, n2-cli), and the profile crate already reaches into both internals (`look_text`, `BindingSet::from_value_lossy`, `record::encode`). Merging also lets the three file stores share one name-validation / reserved-name / atomic-save helper (see D3). | M | low-med (big move, mechanical) |
| S4 | **Prune n2-fs `salvage`**: `SalvageLoad`, `salvage_field/vec/vec_positional/map` have no production implementor (only the test `Cfg`); only `bad_path` / `backup_degraded` are used (by `ProfileStore::load`). Either adopt `SalvageLoad` for profiles and looks (the original intent, and INTERFACES.md says `Profile::load_from`) or delete the trait and move the two helpers next to `atomic_write`. Deleting also drops n2-fs's serde/toml dependency. | S | low |
| S5 | **Decide the fate of unused instruments**: `n2_device::discover` (fingerprint/probe/classify/DeviceFp; the CLI `discover` command does its own enumeration and never calls it), `n2_testkit::{Tape, Recorder, TapePlayer, Rng}` (used only by testkit's own tests), `Registry::{open_with_command, open_with_capability, open_unit}` (the CLI resolves devices in `session.rs` instead), `Profile::plan`, `n2_fs::paths::bindings_dir`, `BindingSet::unbind`, `record::CATEGORY_OFF`. Either wire them in (e.g. `neuron2 discover --probe` using `discover::discover`, `--dry-run` for profile apply using `plan`) or delete them. | S each | low |
| S6 | Split candidates (low value, listed for completeness): `n2_device::synth` (autoprobe + TOML emitter, ~600 lines) could become `n2-autoprobe`; `n2-transport` OS backends could be split per platform. Not recommended now: no second consumer, no compile-time win worth the churn. | M | low |
| S7 | Keep as is: n2-wire (pure protocol, shared by transport/device/testkit), n2-transport, n2-testkit (dev-only), n2-cli. | - | - |

## 2. Duplicates and inconsistencies from isolated work (ranked)

| Rank | Finding | Suggested fix | Effort |
|------|---------|---------------|--------|
| D1 | **Error handling is stringly typed end to end.** Tests and the CLI tip table match substrings of error text (`"VERIFY FAILED"`, `"writes are paused"`, `"not hardware-verified"`, `"is not on"` / `"has no button"` - the latter two exist because bindings and CLI word the same error differently). Rewording one message silently breaks a tip. | Give errors a small `kind` (a custom error type inside anyhow, found by downcast) (`Paused`, `VerifyFailed`, `Unsupported`, `NotConnected`, `Ambiguous`, `Unverified`, `BadInput`) set by the producing crate; tips and tests match on kind. | M |
| D2 | **`persist: bool` vs `Store` vs "plane" vs "slot"/"profile" u8.** `Store` is the domain type, but `Profile.persist`, `Applied.persisted`, CLI `--persist`/`--volatile` (inverted defaults: most writes default to onboard, `bind` defaults to volatile), and button "profile 0..5" are parallel encodings; `WriteGate` comments say "plane". Button slots are not a `Store` at all, yet `write_button` takes one. | Use `Store` in every API; model button slots separately (`ButtonSlot::Direct | Onboard(1..=5)`); one CLI convention (default onboard, `--volatile`), documented. | M |
| D3 | Three file stores, three conventions: looks (`n2_lighting::store`: strict `[A-Za-z0-9_-]{1,64}`, reserved-name list, free functions, hard error on damage), profiles (`ProfileStore` struct, sanitising names, case-insensitive keys, `.bad` backup, lenient migrate), backups (`Backup::save_in(dir)`). The Windows reserved-name list is duplicated (`n2_lighting::store::RESERVED`, `n2_profile::profile::WINDOWS_DEVICE_NAMES`). | One `n2_fs::names` helper (valid stem + reserved names) and one store pattern (struct with `dir`, `save/load/list/delete`). | M |
| D4 | Hex helpers x5: `n2_writes::hex` (upper, spaced), `n2_testkit::tape::hex` (lower), `n2_profile::backup::to_hex/from_hex`, `n2_cli::cmd::bind::hex`, plus `LightReport::preview`. | One `n2_wire::hex` (or another shared util) with `to_hex`/`from_hex`. | S |
| D5 | Test fixtures duplicated across crates: `FAST: PollPolicy` (6 copies), `Unpause` drop guard (4), temp-dir helpers `scratch`/`Tmp`/`TempDir` (7), Naga mock builders with the same stateful pairs (`naga_mock`, `mock()`, `naga_phantom`: 5), hand-written `DeviceDef` literals (`def()`, `full_def()`: 3). | Add `PollPolicy::TEST` (or `fast()`) in n2-device, a `TempDir` + `Unpause` in n2-testkit, and a `naga_phantom()` builder in testkit that takes the register map from the curated def (testkit cannot depend on n2-device, so the builder takes `(set, get)` pairs). | S-M |
| D6 | Parallel vocabularies: `Capability` (n2-data) vs registry command-name strings vs ledger `Op.name`; the CLI adds `Need::{Cap, AnyOf}` on top. Capability->command mapping lives in `Capability::required_commands`, the ledger holds the opcodes, the device TOML both. `WriteGate::spec(name, Some(op))` then checks name and opcode agree. | Key the ledger by `Capability` (each capability names its getter/setter `Op`), so `required_commands` and the gate's `spec` checks derive from one table. | M |
| D7 | `n2-cli/src/reading.rs` is mostly a re-export of `n2_device::read` plus two policies (`polling`, `polling_after_write`) that duplicate the gate's legacy/hi-res choice in `WriteGate::set_polling_hz`. | Return the read-back rate from the gate (it already reads it) instead of reading again; move `battery` policy into `n2_device::read`. | S |
| D8 | `PROBE_TX` was defined twice in n2-device (discover, synth) and serial decoding twice (`read::serial`, synth) - fixed in this pass. `n2_bindings::read_record` rebuilt `ButtonRecord(rec.0)` from an identical type - fixed. | done | - |
| D9 | `Device::open` (n2-device) and `Registry::connected` / CLI `session::unknown` / `synth::claimed` / `discover` each re-implement "is this a Razer control pipe" (`vid == RAZER_VID && feature_len == RAZER_FEATURE_LEN`). | `n2_device::is_razer_control_pipe(&HidDeviceInfo)`. | S |
| D10 | `n2_cli::session` reimplements device selection that `Registry::open_with_capability` / `open_unit` also provide (with different ambiguity rules). | Move `resolve(need, intent)` into the registry, delete the unused registry variants. | S |

## 3. Doc drift in docs/INTERFACES.md

- n2-writes: "`write_button` ... `Store::Persist` is REFUSED (unproven)" - no longer true (see C1).
- n2-fs: "`Profile::load_from(&profiles_dir().join("x.toml"))`" - `Profile` does not implement `SalvageLoad`; nothing does (S4).
- "Signature stubs (Phase 0 ...)" section is historical; the stubs were all replaced. Delete it.
- n2-device lists `pub use n2_data::{...}` and "`ButtonRecord` re-exported by n2_writes" as API; both are the re-export hacks S1/S2 remove.
- The derive set of several types shrank in this pass (e.g. `Status`, `Op`, `Report` are no longer `Copy`; `Rgb` lost `Eq/Hash/Default/Serialize`); INTERFACES.md never promised derives except "`HidDeviceInfo` ... Clone" and "`Device` ... Debug", which are kept.

## 4. Suggested order

1. C1, C2, C3 (small, user-visible correctness).
2. S1 (merge writes into device; turns the setter guard into a visibility rule).
3. S2 + D9 + D10 (one import path, one "control pipe" predicate, one resolver).
4. D1 (error kinds) - before S3 so the move does not carry string matching along.
5. S3 + D3 (settings crate with one store pattern), S4 (salvage), S5 (dead instruments).
6. D2, D6 (vocabulary unification) last: they touch every layer.

## Done during the review (trivial, single-crate, behaviour-preserving)

- n2-device: `synth` reuses `discover::PROBE_TX` and a shared `read::printable_prefix` for serial
  strings; removed the unused `Device::poll_policy` getter.
- n2-writes: removed the unused `LightReport::preview` (its only use was a golden-string test).
- n2-bindings: `read_record` returns the device's `ButtonRecord` instead of re-wrapping it.
- n2-writes: doc comments on `BUTTON_PERSIST_PROVEN` / `write_button` now describe what the code
  does (C1) instead of "Persist is refused".
- n2-cli: the `dpi stages` tip suggested a non-existent `dpi stages set` subcommand.

## Execution log

One jj commit per item, in the suggested order. Every item passed `cargo test --workspace`,
`cargo clippy --workspace --all-targets` (0 warnings) and the Linux `cargo check` before its commit.

- C1: NOT done (owner decision pending). `bind set/clear --persist`, `profile apply --persist` and
  `Backup::restore(.., Persist)` still write the volatile direct profile 0 while reporting persist;
  the tests pinning that behaviour are unchanged.
- C2: done. `WriteGate` remembers when it switched a `Driver`-custody device into driver mode and
  puts the prior mode back on drop (best effort, skipped while paused). `set_device_mode` /
  `release_custody` clear that memo. Not verified on hardware: whether the BlackWidow keeps a
  host-written static colour after returning to firmware mode.
- C3: done. `n2_writes::payload` (now `n2_device::writes::payload`) owns `DPI_MIN/DPI_MAX`,
  `MAX_DPI_STAGES` (re-exported from `read`), `LEGACY_POLLING_HZ`, `HIRES_POLLING_HZ`; profile
  range checks and the CLI (clap ranges, stage count, polling tiers) use them. CLI behaviour change
  (intended by the item): `neuron2 dpi` / `dpi stages` now accept 100..=45000 (was 100..=30000).
- C4: done. `Profile::capture(device, name, store)` reads DPI, stages and matrix brightness
  (new `read::brightness_percent_in`) from `store`'s plane and sets `persist` from it. CLI:
  `profile save` captures the live plane, or the onboard plane with `--persist` (it says which in
  a `note:` line); `profile diff A` reads the plane A targets; `profile backup` stays live.
- C5: done (removed, not documented). `read::dpi_stages` needs the def's `dpi_stages_active`
  (04/86) and errors without it; `Capability::DpiStages` now requires `dpi_stages_active` (the
  getter the read uses) instead of `dpi_stages` (04/83). Both built-ins are unaffected (the Naga
  has both, the BlackWidow neither); a synthesized def whose 04/86 probe did not answer no longer
  claims stage reads.
- C6: done. `verify_lit` picks exact (matrix) or coarse (legacy) verification from
  `LightingDef::protocol`; a test pins a matrix def with a non-0x0F `lighting_state` getter.
- S1: done. The n2-writes crate is gone (no thin re-export crate kept): it is `n2_device::writes`
  (`mod.rs` = the gate, `payload`, `lightwire`, `gate_tests`), with `WriteGate`,
  `set_writes_paused`, `writes_paused` re-exported at the n2-device root. `Device::exec_setter`,
  `SetterCall` and `LightReport::to_call` are `pub(crate)`; the workspace source-scan test
  `only_the_gate_calls_exec_setter` was deleted and replaced by `compile_fail` doctests that pin
  the visibility rule. The `pub use n2_device::ButtonRecord` hack went with the crate.
- S2: done (kept n2-data, deleted the re-export). Every n2-data type is imported from `n2_data`
  only; the one stray `n2_device::DeviceDef` import (n2-cli `session.rs`) was fixed.
- D9: done. `n2_device::is_razer_control_pipe(&HidDeviceInfo)`; used by `discover`, `synth`
  (its private `claimed` is gone) and the CLI (`unknown`, `discover`). `Device::open` keeps its
  def-specific test (`def.vendor_id` + the def's control triple): it is not the generic predicate.
- D10: done. `Registry::{unknown, candidates, resolve, resolve_any}` plus `Need` / `Intent` live in
  n2-device with the CLI's rules unchanged (reads take the first match, writes refuse ambiguity,
  the "not known yet" / "no recognized ..." messages are byte-identical). `Registry::connected`
  now carries the "enumerating HID devices" context the CLI used to add. Deleted:
  `Registry::{open_with_command, open_with_capability, open_unit}`, `synth::unknown_present`
  (a sorted duplicate of `unknown`) and the CLI `session` module (its tests moved to the registry).
- D1: done. `n2_data::error` (n2-data gained the `anyhow` dependency, nothing else): `ErrorKind`
  (`Paused, VerifyFailed, Unsupported, NotConnected, NoMatch, UnknownDevice, Ambiguous, Unverified,
  NotFound(Subject), BadInput(Subject)`), `KindError` (displays as its message only, so every
  message is byte-identical) and `kind_of` (downcast; the outermost kinded layer wins). The plan's
  `NotConnected` was split into `NotConnected` / `NoMatch` / `UnknownDevice` and `NotFound` was
  added so every old tip keeps its own kind. Producers tagged in n2-device (gate, payload, read,
  registry), n2-bindings, n2-lighting, n2-profile and the CLI. `ApplyOutcome::failed` holds
  `anyhow::Error` (rendered `{:#}` where it was a string before, same text) so `bind set` keeps
  the VerifyFailed kind; `spec::parse_output` adds a kinded context instead of re-formatting.
  `tips.rs` maps kind -> tip; `render_error` takes the error. The hidraw open error now keeps its
  `io::Error` in the chain (same text) and the CLI gives the access tip on `PermissionDenied`.
  Tests: gate/registry/bindings/lighting/profile/CLI tests assert kinds; assertions on text that
  is not a kind (e.g. "did you mean", "out of range") remain.
  Tip differences (all on paths the CLI's own checks make unreachable or rare): gate
  `"cannot set its polling rate"` and `reading::polling`'s `"cannot report its polling rate"` are
  `Unsupported` (no tip; the old `"polling rate"` needle gave them the polling tip); gate
  `"is not a polling tier"` and look-store `"no saved look called"` now get the polling / look-list
  tip; the dead `"not implemented yet"` needle is gone. On Windows the transport's CreateFile
  failure never carried OS text, so the old `"access is denied"` needle never fired; still true.
- S3 + D3: done together (one commit: the store unification needed the merged crate).
  n2-lighting, n2-bindings and n2-profile are one crate, `n2-settings`, with modules `look`,
  `layout`, `bindings`, `profile` (`profile::model` is the old `profile.rs`), `store`
  (`store::looks`, `store::profiles`); the main types are re-exported at the crate root. D3:
  `n2_fs::names::{RESERVED_DEVICE_NAMES, is_reserved, is_strict_stem}` replaced the two copies of
  the reserved-name list; looks became `LookStore { dir }` (was free functions) with the same
  `new/default_dir/dir/path/save/load/list/delete` shape as `ProfileStore`; `store::save_file`
  is the one create-dir + atomic-write step (looks, profiles, `Backup::save_in`). Kept different on
  purpose (user-visible behaviour): look names stay strict and a damaged look is an error;
  profile names stay sanitised/case-folded with `.bad` backups and migration; `list`/`delete`
  return types follow those semantics. IO-failure context text is now "cannot create/write <path>"
  for profiles and backups too (was "creating/writing <path>"). The CLI `profile backup` settings
  snapshot still writes its file itself (n2-cli kept minimal). Backups did not get a store struct:
  `Backup::{save_in, load, list}` already take the directory.
- S4: done (deleted, not adopted). `SalvageLoad`, `salvage_field/vec/vec_positional/map` and their
  tests are gone; `bad_path` / `backup_degraded` moved into `n2_fs::atomic` (root re-exports)
  with one test of the slot rules. n2-fs dropped serde, toml and the (unused) anyhow dependency.
- S5: done, all by deletion (wiring them in would have added CLI surface, e.g. `discover --probe`
  or `profile apply --dry-run`, while the CLI output is being reworked separately): the
  `n2_device::discover` module (fingerprint/probe/classify/`DeviceFp`; `PROBE_TX` moved into
  `synth`), `n2_testkit::{Tape, Recorder, TapePlayer, Event, Rng}` (modules `tape`, `rng`),
  `Registry::{open_with_command, open_with_capability, open_unit}` (already gone in D10),
  `Profile::plan` (and its four tests), `n2_fs::paths::bindings_dir`, `BindingSet::unbind`,
  `record::CATEGORY_OFF`. The CLI `discover` command is unaffected (it never used the module).
- S6: consciously NOT done, as the plan recommends (no second consumer, no compile-time win).
- S7: nothing to do by definition (keep n2-wire, n2-transport, n2-testkit, n2-cli).
- D4: done. `n2_wire::hex::{to_hex, to_hex_spaced, from_hex}` replaced the gate's `hex`, the
  backup's `to_hex/from_hex` and the CLI bind `hex` (the testkit tape copy went with S5). Output
  formats are unchanged (gate diagnostics uppercase spaced; records lowercase contiguous).
  n2-settings now depends on n2-wire.
- D5: done except the hand-written `DeviceDef` literals. `PollPolicy::TEST` replaced the six
  `FAST` copies; `n2_testkit::{TempDir, on_drop/OnDrop, naga_phantom/naga}` replaced the
  `Unpause` guards (4), the `scratch`/`Tmp`/CLI `TempDir` helpers (n2-fs, n2-device registry,
  settings looks/profiles/backup/device tests; the CLI re-exports testkit's `TempDir`) and the
  identical stateful-Naga builders (gate tests, profile and bindings device tests). The phantom's
  register map comes from the ledger (testkit cannot see the def). Kept: the CLI's richer
  `naga_phantom` (seeded readings for the e2e reads), the look/widow mini-mocks, and the synthetic
  `def()` / `full_def()` literals (they test specific minimal command sets on purpose).
  n2-fs gained an `n2-testkit` dev-dependency (no cycle: testkit needs only wire/transport).
- D7: done. `WriteGate::set_polling_hz` returns the rate it read back (from the getter the write
  went through) and the CLI uses it instead of re-reading (`polling_after_write` is gone); the
  `battery` and `polling` read policies moved to `n2_device::read::{battery, polling_rate}`;
  n2-cli `reading.rs` (otherwise re-exports) was deleted and the commands call `n2_device::read`.
- D2: partly done. Done: `Store` is documented as THE plane type ("plane" in messages means a
  `Store`); `Applied { persisted: bool }` became `Applied { store: Store }`; `Profile::store()`
  maps the file's `persist` bool (kept as a bool: file format unchanged); button profiles are a
  separate type, `n2_data::ButtonSlot::{Direct, Onboard(1..=5)}`, used by every READ path
  (`read::button_function`, `bindings::read_record`, `BindingSet::capture`, `Backup::capture`;
  `Backup.slot` stays a number in the file; `bind list --slot N` is converted and validated);
  the gate's private `DIRECT_PROFILE` is `ButtonSlot::Direct`. NOT done, because both are C1:
  `WriteGate::write_button` still takes a `Store` (what `Persist` should mean for a button is the
  open C1 decision), and the CLI convention stays split - `bind set/clear` default to the live
  profile with `--persist` while every other write defaults to onboard with `--volatile`; flipping
  bind to "default onboard" would make every bind report a persist C1 does not deliver. Both are
  documented in docs/CLI.md (Writes, bind, Known limits).
- D6: done. The ledger moved from n2-wire to `n2_data::ledger` (n2-data sits below every user,
  and `Capability` lives there; n2-wire keeps a test that every op fits the report body). Each
  capability names its ops (`Capability::ops`); `required_commands()` is derived from them
  (ledger names are the definition's command names), so `DeviceDef::supports` and the gate read
  one table. The gate's `spec(name, Some(op))` pairs became `spec(&op)` (looked up by
  `op.name`) and `require(cap)` = supports + every op of `cap` defined with exactly the ledger
  opcode; `set_dpi` now requires `SetDpi` + `Dpi`, stages `SetDpiStages` + `DpiStages`, polling
  `SetPolling(2)` + `Polling(2)`, buttons `ButtonFunction`. Behaviour difference: a definition
  missing a GETTER now fails with "does not support DPI (read)" (kind `Unsupported`) instead of
  "has no 'dpi' command" (also `Unsupported`). `read.rs` uses `ledger::X.name` instead of
  string literals. The CLI's `Need::{Cap, AnyOf}` stays (it is a selection rule over
  capabilities, not another vocabulary). Lighting commands are per-definition and stay by name.
- Section 3 (doc drift): fixed. docs/INTERFACES.md no longer claims `write_button` refuses
  Persist (it documents C1), no longer describes `SalvageLoad` / `Profile::load_from`, the
  historical "Signature stubs" section is gone, and the `pub use n2_data::{...}` /
  `ButtonRecord` re-export lines are replaced by the post-S1/S2 API. Crate diagrams in
  Cargo.toml, README.md and INTERFACES.md show the 8-crate graph
  `n2-data -> n2-fs -> n2-wire -> n2-transport -> n2-device (incl. writes) -> n2-settings -> n2-cli`.
- Field access through wrappers (owner question, decided per case): no `Deref` was added anywhere.
  `ButtonRecord` (a byte record) got `AsRef<[u8]>` and the hex encoders take `impl AsRef<[u8]>`,
  so `to_hex(&rec.0)` became `to_hex(rec)`. `Look::validate` takes `&DeviceDef` (it only needed
  the definition; callers and its test no longer build a `Device`). The gate got private
  `def()` / `lighting()` accessors replacing four `self.device.def.name` chains and three copies
  of the `.lighting.as_ref().context(..)` lookup. Kept as plain field access, on purpose:
  `Button.0` (the public id; the device layer and `DeviceDef::button` take a `u8` because they
  cannot see `Button`), `Op.name` / `def.name` / `spec.id` (a struct's own natural data).
- imports (owner addition): 13 relative paths in non-test code became crate-relative - 10 in
  n2-cli `cmd/*` (`use super::{Ctx, ..}` -> `use crate::cmd::{..}`, one `super::light::load_look`
  call), 2 in n2-settings `look.rs` serde helper modules (`use super::{Repr, Rgb}` ->
  `crate::look::Repr` + `n2_data::Rgb`), 1 visibility in n2-fs `atomic.rs`
  (`pub(super)` -> `pub(in crate::atomic)`). No `self::` paths existed. What remains is only
  `use super::*;` inside `#[cfg(test)]` modules.
- normalize (owner addition): every tracked text file was run through `sed -i 's/\r$//'`; it
  changed nothing. A byte-level check (`tr -cd '\r' | wc -c` on every blob) finds no CR in any
  file of any of the commits above, including the initial import, and `git ls-files --eol` shows
  `i/lf w/lf` for all 94 files. (In this Git Bash, `grep -c $'\r'` / `git grep $'\r'` report
  false positives on every file; the byte count is the reliable check.)
