# neuron2 command reference

`neuron2` configures a Razer device and leaves the result in the device. There is no daemon: every
command opens the device, does one job, and exits.

```
neuron2 [--json] [--safe] [--pid <hex>] <command>
```

| Flag | Meaning |
| --- | --- |
| `--json` | One JSON document on stdout. Errors go to stderr as `{"error": "...", "tip": "..."}`. |
| `--safe` | Read-only: every device write is refused (`writes are paused (--safe)`). |
| `--pid <hex>` | Act on the device with this pid (`00a8`, `0xA8`) when several are connected. |

The flags work before or after the command. Reads take the first matching device; **writes refuse to
guess** and stop with `several devices match` until `--pid` picks one.

Exit codes: `0` success, `1` the command failed (message and `tip:` on stderr), `2` the command line
was not understood.

## Writes: what "verified" means

Every write goes through `n2_device::WriteGate`: take custody (device mode), write the volatile plane,
read it back and compare, then (unless `--volatile`) write the onboard plane and compare again. The
commands report the value they read back, never the value they were asked for:

```
$ neuron2 dpi 1600
DPI -> 1600 x 1600  [verified]
```

A mismatch is reported as `MISMATCH` (and the gate raises `VERIFY FAILED` when the device does not
hold the value). Bad input (a DPI of 50, polling at 750 Hz, a stage that is not in the list) is
rejected **before** anything is sent. Stores: writes default to onboard; `--volatile` keeps them to
the session. Buttons are the exception, see [bind](#bind).

## Devices

### `list`
Recognized devices, and unrecognized Razer control pipes (`new device ...: run neuron2 adopt`).
JSON: `{"devices":[{"name","codename","pid","mode"}],"unknown":[{"name","pid"}]}`.

### `info`
Firmware, device mode, DPI, polling, brightness, battery and the capability list of one device. A
reading is attempted only if the device definition declares it. With several devices connected
`info` shows the first and says `(1 of 2 devices; --pid to pick)`.
JSON: `name codename pid [device{index,of}] [firmware] [mode] [dpi{x,y}] [polling_hz] [brightness]
[battery{percent,charging}] capabilities[]`.

### `discover`
Every Razer HID interface on the bus (read-only), whether it is a control pipe, and whether a
definition covers it. JSON: `{"interfaces":[{pid,product,usage_page,usage,feature_len,control,recognized,definition}]}`.

### `adopt [--dry-run]`
Probes unknown Razer control pipes (getters only) and writes `devices/auto/razer-<pid>.toml`, plain
config you can edit. Existing files are never overwritten. `--dry-run` prints the definition it
would write. JSON: `{"adopted":[{pid,name,path}],"skipped":[...],"dry_run":bool}`.

### `battery`
`Battery: 80% (charging)`. JSON `{"percent","charging"}`.

### `setup [--adopt]`
Creates the data directories, lists hardware, tests that each recognized device can be opened (and
says how to fix access if not), and with `--adopt` learns unknown devices.

## Settings

### `dpi [VALUE] [--y Y] [--volatile]`
No value reads. `VALUE` is 100 to 45000 (the same range profiles accept); `--y` sets a different vertical DPI.
JSON: `{"x","y","requested":{x,y}|null,"verified":bool|null}`.

### `dpi stages [VALUES...] [--active N] [--volatile]`
The list the DPI button cycles through (1 to 5 values). No values reads. `--active` counts from 1 and
must be in the list. JSON: `{"stages":[x...],"stages_xy":[{x,y}],"active_index","active"[,"requested","verified"]}`.

### `polling [HZ]`
125, 250, 500, 1000, and 2000/4000/8000 on devices with the hi-res command. A rate the device does
not take is an error, never snapped. JSON `{"hz","requested","verified"}`.

### `brightness [PCT] [--volatile]`
0 to 100. JSON `{"percent","requested","verified"}` (verified allows one rounding step: the device
stores 0..255).

## Lighting

### `light` / `light show`
The lighting protocol, LED count, brightness, the key names of the matching layout and the saved looks.

### `light static <COLOUR> [--volatile]`
Whole-device colour: hex (`ff8000`, `#f80`) or a name (`neuron2 catalogue colours`).

### `light keys <KEY=COLOUR>... [--base COLOUR] [--volatile]`
A per-key map. `KEY` is an LED index (`row * cols + col`) or a key name from the device's layout
(`esc`, `w`). `--base` paints every other key. Per-key maps are volatile and need a device with a
custom-frame command.

### `light look list | show NAME | save NAME [--colour C] [--key K=C]... | delete NAME | apply NAME [--volatile]`
Saved looks, one `<name>.toml` per look under the data directory's `looks/`. A look that cannot be
stored onboard (legacy boards, per-key maps) is applied to the session and the output says so
(`"persist": false` against `"requested_persist": true`).

## bind

Buttons are the ids in the device definition (decimal, or hex with `0x`). Outputs are `ctrl+s` /
`key:ctrl+s`, `mouse:back`, `dpi:cycle` (`neuron2 catalogue`).

### `bind list [--slot N]`
Each listed button's current function read from the device (slot 0 is the live profile).
JSON `{"device","pid","profile","buttons":[{id,stock,record,bind,factory}|{id,stock,error}]}`.

### `bind set <BUTTON> <OUTPUT> [--persist] [--allow-unverified]`
Writes the button function and reads it back. Only keyboard encodings are confirmed on hardware;
`mouse:` and `dpi:` binds are refused unless `--allow-unverified`. Buttons are written to the live
profile by default; `--persist` asks the writer to store them onboard, which is **not hardware-proven**
(see "Known limits").

### `bind clear <BUTTON> | --all [--persist]`
Back to the factory function.

## Profiles

A profile is a named bundle (DPI, stages, polling, brightness, a look, bindings, `persist`) stored as
`profiles/<name>.toml`.

| Command | Does |
| --- | --- |
| `profile list` | Saved profiles, `*` marks the last applied. |
| `profile show NAME` | The profile as TOML, plus load warnings. |
| `profile apply NAME [--volatile\|--persist] [--allow-unverified]` | Write every set field; fields are independent, a field the device lacks or refuses is reported under `skipped` and the rest still go. Binding writes are preceded by a backup of the button table. |
| `profile save NAME [--look NAME] [--persist]` | Capture the device's settings (DPI, stages, polling, brightness, bindings): the live session plane, or with `--persist` the onboard plane (what survives a replug), which also marks the profile to flash when applied. Lighting cannot be read back, so add a saved look with `--look`. |
| `profile delete NAME` | Delete. |
| `profile diff A [B]` | Field-level differences between two profiles, or A against the connected device (read on the plane A targets: onboard when A persists, live otherwise). |
| `profile backup` | Write each connected device's settings and button table under `backups/`. |

`profile apply` JSON: `{"profile","device","pid","persist","applied":[..],"skipped":[{field,reason}],"backup","complete","warnings"}`.
A profile with out-of-range values is rejected before any write.

## catalogue [keys|modifiers|mouse|dpi|colours]
Everything the command line can name. `--json` returns `{topic:[{name,value}]}`.

## Data directory

`%LOCALAPPDATA%\neuron2` on Windows, `$XDG_DATA_HOME/neuron2` (or `~/.local/share/neuron2`) on
Linux; `NEURON2_RUN_DIR` overrides it and a `portable.flag` next to the executable makes the
executable's folder the data directory. Layout: `profiles/ looks/ devices/ devices/auto/ backups/`.

## Linux access

neuron2 talks to `/dev/hidraw*`, which needs read/write for your user. Grant it with a udev rule, for
example `/etc/udev/rules.d/99-razer.rules`:

```
KERNEL=="hidraw*", ATTRS{idVendor}=="1532", TAG+="uaccess"
```

then `sudo udevadm control --reload && sudo udevadm trigger` and replug the device. On Windows, close
Razer Synapse or other HID tools if `setup` reports `cannot open`.

## Errors and tips

Failures print `error: <what>` and, when there is a known next step, `tip: <what to do>`:

```
$ neuron2 --safe dpi 1600
error: writes are paused (--safe)
tip: drop --safe to let this command write to the device
```

## What is not here

No daemon (`run`, `watch`, live reassert), no triggers, gestures, radial menus, casts, macros,
pocket, twin, feel, audio, clipboard, screenshot, profiling, pads or rumble, no scripting. A bind is
a firmware button function written into the device, or it does not exist.

## Known limits

- Mouse-button and DPI-step button records follow the documented category layout but are not
  hardware-confirmed, hence `--allow-unverified`.
- Button `--persist` goes through the same direct-profile write as the volatile path; whether it
  survives a replug on a given device is unproven.
- Per-key lighting maps are volatile only, and only on devices with a custom-frame command.
- Lighting colours cannot be read back, so captured profiles carry no look.
- `adopt` needs a device that answers the Razer getters; its output is a best-effort definition.
