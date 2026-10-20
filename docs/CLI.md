# neuron2 command reference

`neuron2` configures a Razer device and leaves the result in the device. There is no daemon: every
command opens the device, does one job, and exits. Everything it prints is a table.

## The grammar

```
neuron2 [command] [verb or name] [arguments...] [modifier words...]
```

No dashes, no flags: everything is a word. The bare command shows state, a verb changes
something, `help` explains. `neuron2 help` lists the commands and the modifier words;
`neuron2 <command> help` lists that command's verbs, arguments, modifiers and examples.
(`-h` and `--help` print the same help; they are a courtesy and not part of the grammar.)

- `neuron2` alone is the overview: the connected devices with their DPI, polling, brightness,
  battery and last applied profile, then the commands.
- A bare command shows the current state (`neuron2 polling`, `neuron2 bind`, `neuron2 profile`).
  There is no `show` and no `list` verb; asking for one is an error that points at the bare command.
- Every bare command and every change ends with a `next` table of copy-pasteable command lines.
- A number can stand in for `set`: `neuron2 polling 1000` is `neuron2 polling set 1000`.

### Modifier words

They go after the arguments, in any order.

| Word | Meaning | Applies to |
| --- | --- | --- |
| `safe` | read-only: every device write is refused (`writes are paused`) | any command |
| `on PID` | act on the device with this pid (`00a8`, `0xA8`) when several are connected | any command |
| `volatile` | session only: do not write onboard memory | `dpi set`, `dpi stages set`, `brightness set`, `light static`, `light keys`, `light look apply`, `profile apply` |
| `persist` | store onboard (buttons: the live profile and the active onboard slot, each read back; profiles: flash when applied) | `bind set`, `bind clear`, `profile apply`, `profile save` |
| `unverified` | also write encodings that are not hardware-verified (mouse and DPI-step binds) | `bind set`, `profile apply` |
| `dry` | show what would be written, write nothing | `adopt` |
| `all` | print everything inline: no pager, even when the output is taller than the terminal | any command |

A modifier a verb does not take is a usage error before anything is sent. Reads take the first
matching device; **writes refuse to guess** and stop with `several devices match` until `on PID`
picks one. A name equal to a modifier word (a profile called `dry`) works as long as it is an
argument rather than a trailing word.

Exit codes: `0` success, `1` the command failed (`error:` and `tip:` on stderr), `2` the command
line was not understood (same style on stderr; unknown words suggest the closest verb or command).

## Output

Every result is a sequence of tables. On a terminal they are rounded Unicode boxes (`╭─┬─╮`); when
stdout is a pipe or file, or `NO_COLOR` is set, or `TERM=dumb`, they are plain ASCII (`+---+`), so
scripts never see box glyphs. `NEURON2_TABLE=unicode|ascii` overrides the guess. Errors are never
tables; they go to stderr.

Tables are fitted to the terminal width: `COLUMNS` when set, else the terminal's width,
else 100 on a terminal (piped output is not wrapped unless `COLUMNS` says so). Wide tables shrink
their widest columns first and wrap text at word boundaries; below 40 columns each row becomes a
`HEADER: value` block.

When stdout and stdin are both terminals and the output has more lines than the terminal has
rows, it opens in a scrolling pager on the alternate screen, like `less -X`: quitting restores
what the terminal showed before and prints nothing, and the exit code is unchanged. Nothing is
ever cut. The pager shows the output a screen at a time with a reverse-video status line
(`lines 1-38 of 212  (q quit, j/k, ctrl+d/u, space/b, g/G)`); resizing the window re-fits the
tables to the new width.

| Keys | Action |
|---|---|
| `j`, Down, Enter | line down |
| `k`, Up | line up |
| Ctrl+D / Ctrl+U | half page down / up |
| Space, PageDown, Ctrl+F / `b`, PageUp, Ctrl+B | page down / up (one line of overlap) |
| `g`, Home / `G`, End | top / bottom |
| `q`, Esc, Ctrl+C | quit |

A pipe, a redirect, output that fits, a missing terminal size, or the `all` word prints
everything inline with no escape sequences. Errors go to stderr and are never paged.

## Writes: what "verified" means

Every write goes through `n2_device::WriteGate`: take custody (device mode), write the volatile
plane, read it back and compare, then (unless `volatile`) write the onboard plane and compare
again. A write prints one row per field: what it was, what was asked, what the device holds now,
and `verified` or `MISMATCH`:

```
$ neuron2 dpi set 1600
╭──────────────────────────────────────────────────────────╮
│ DPI (onboard)                                            │
├───────┬───────────┬─────────────┬─────────────┬──────────┤
│ FIELD │ WAS       │ REQUESTED   │ NOW         │ RESULT   │
├───────┼───────────┼─────────────┼─────────────┼──────────┤
│ dpi   │ 800 x 800 │ 1600 x 1600 │ 1600 x 1600 │ verified │
╰───────┴───────────┴─────────────┴─────────────┴──────────╯

╭────────────────────────────────────────────────────────╮
│ next                                                   │
├──────────────────┬─────────────────────────────────────┤
│ COMMAND          │ WHAT IT DOES                        │
├──────────────────┼─────────────────────────────────────┤
│ neuron2 dpi      │ see the current state               │
│ neuron2 dpi help │ verbs, arguments and modifier words │
╰──────────────────┴─────────────────────────────────────╯
```

Bad input (a DPI of 50, polling at 750 Hz, a stage that is not in the list) is rejected **before**
anything is sent. Writes default to onboard; `volatile` keeps them to the session. Buttons are the
exception: they default to the live profile and go onboard only with `persist`, see [bind](#bind).

## Devices

### `neuron2`
The overview described above.

### `info`
Firmware, device mode, DPI, polling, brightness and battery of one device, then a capabilities
table (capability, read, set; ✓ / – on a Unicode terminal, yes / - in ASCII). A reading is
attempted only if the device definition declares it. With several devices `info` shows the first
and says `1 of 2 (add `on <pid>` to pick)`.

### `discover`
Every Razer HID interface on the bus (read-only), whether it is a control pipe, and which definition
covers it.

### `adopt [dry]`
Probes unknown Razer control pipes (getters only) and writes `devices/auto/razer-<pid>.toml`, plain
config you can edit. Existing files are never overwritten. `dry` prints the definition it would
write. New unrecognized devices also appear under the overview and `setup`.

### `battery`
Level and charging state.

### `setup [adopt]`
Creates the data directories, lists hardware, tests that each recognized device can be opened (and
says how to fix access if not), and with `adopt` learns unknown devices.

## Settings

### `dpi`, `dpi set X [Y]`
The bare command reads. `X` is 100 to 45000 (the same range profiles accept); `Y` sets a different
vertical DPI. Modifier: `volatile`.

### `dpi stages`, `dpi stages set VALUES... [active N]`
The list the DPI button cycles through (1 to 5 values). `active` counts from 1 and must be in the
list. Modifier: `volatile`.

### `polling`, `polling set HZ`
125, 250, 500, 1000, and 2000/4000/8000 on devices with the hi-res command. A rate the device does
not take is an error, never snapped.

### `brightness`, `brightness set PCT`
0 to 100 (verified allows one rounding step: the device stores 0..255). Modifier: `volatile`.

## Lighting

### `light`
The lighting protocol, LED count, brightness, the key names of the matching layout and the saved
looks.

### `light static COLOUR`
Whole-device colour: hex (`ff8000`, `#f80`) or a name (`neuron2 catalogue colours`).

### `light keys KEY=COLOUR... [base COLOUR]`
A per-key map. `KEY` is an LED index (`row * cols + col`) or a key name from the device's layout
(`esc`, `w`). `base` paints every other key. Per-key maps are volatile and need a device with a
custom-frame command.

### `light look`, `light look NAME`, `light look save NAME [colour C] [key K=C]...`, `light look delete NAME`, `light look apply NAME`
Saved looks, one `<name>.toml` per look under the data directory's `looks/`. The bare `look` lists
them, `look NAME` shows one. A look that cannot be stored onboard (legacy boards, per-key maps) is
applied to the session and the output says so.

## bind

Buttons are the ids in the device definition (decimal, or hex with `0x`). Outputs are `ctrl+s` /
`key:ctrl+s`, `mouse:back`, `dpi:cycle` (`neuron2 catalogue`).

### `bind`, `bind slot N`
Each listed button's current function read from the device (slot 0, the default, is the live
profile; 1 to 5 are the onboard slots).

The firmware keeps one button table per profile: the live (direct) profile 0, which is what the
buttons do right now and is lost on a replug, and onboard slots 1 to 5 (as many as the device
definition declares with `onboard_profiles`), stored in the device. The active onboard slot is
the one the firmware loads; neuron2 reads it (`05/84`) and never switches it.

### `bind set BUTTON OUTPUT`
Writes the button function and reads it back. Only keyboard encodings are confirmed on hardware;
`mouse:` and `dpi:` binds are refused unless `unverified`. Buttons are written to the live profile
by default. With `persist` the same record is written to the live profile and then to the active
onboard slot, each verified by reading that slot back; the title names exactly what was written
(`bind set (live profile + onboard slot 1)`) and there is one row per slot:

```
$ neuron2 bind set 0x40 a persist | cat
+-------------------------------------------------------------------+
| bind set (live profile + onboard slot 1)                          |
+----------------------------+-------+-----------+-------+----------+
| FIELD                      | WAS   | REQUESTED | NOW   | RESULT   |
+----------------------------+-------+-----------+-------+----------+
| button 64 (live profile)   | key:1 | key:a     | key:a | verified |
| button 64 (onboard slot 1) | key:1 | key:a     | key:a | verified |
+----------------------------+-------+-----------+-------+----------+
```

followed by a `notes` table: `written to onboard slot 1 (the active one), verified by read-back;
replug survival not yet confirmed on hardware` (see "Known limits"). A device whose definition declares no onboard slots,
or whose active slot cannot be read, refuses `persist` before anything is written. If the live
write fails, the onboard slot is not touched.

### `bind clear BUTTON`, `bind clear all`
Back to the factory function, in the live profile, or with `persist` in the live profile and the
active onboard slot.

## Profiles

A profile is a named bundle (DPI, stages, polling, brightness, a look, bindings, persist) stored as
`profiles/<name>.toml`.

| Command | Does |
| --- | --- |
| `profile` | Saved profiles, `*` marks the last applied. |
| `profile NAME` | One profile, field by field, plus load warnings. |
| `profile apply NAME [volatile\|persist] [unverified]` | Write every set field; fields are independent, a field the device lacks or refuses is reported as skipped and the rest still go. Bindings of a persisting profile go to the live profile and the active onboard slot (each `applied` line names the slots: `button 64 = ctrl+s (live profile + onboard slot 1)`); a device without onboard slots skips `bindings` with the reason. Binding writes are preceded by a backup of each button table about to change (one `backup` row per slot). |
| `profile save NAME [look NAME] [persist]` | Capture the device's settings (DPI, stages, polling, brightness, bindings): the live session plane, or with `persist` the onboard plane (what survives a replug: bindings from the active onboard slot), which also marks the profile to flash when applied. Lighting cannot be read back, so add a saved look with `look`. |
| `profile delete NAME` | Delete. |
| `profile diff A [B]` | Field-level differences between two profiles, or A against the connected device (read on the plane A targets: onboard when A persists, live otherwise). |
| `profile backup` | Write each connected device's settings and button tables (the live profile, and the active onboard slot when the device has one) under `backups/`. |

A profile with out-of-range values is rejected before any write. A profile named like a verb
(`apply`, `save`, ...) cannot be shown by `profile NAME`; pick another name.

## catalogue [keys|modifiers|mouse|dpi|colours]
Everything the command line can name, one table per topic.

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

Failures print `error: <what>` and, when there is a known next step, `tip: <what to do>`, on
stderr:

```
$ neuron2 dpi set 1600 safe
error: writes are paused (`safe`)
tip: drop `safe` to let this command write to the device
```

An unknown word names the closest verb or command:

```
$ neuron2 polling sett 500
error: unknown word 'sett' for `neuron2 polling`
tip: did you mean 'set'? see `neuron2 polling help`
```

Old-style options are rejected with the word to use instead (`--volatile` is `volatile`).

## What is not here

No daemon (`run`, `watch`, live reassert), no triggers, gestures, radial menus, casts, macros,
pocket, twin, feel, audio, clipboard, screenshot, profiling, pads or rumble, no scripting. A bind is
a firmware button function written into the device, or it does not exist.

## Known limits

- Mouse-button and DPI-step button records follow the documented category layout but are not
  hardware-confirmed, hence `unverified`.
- Button `persist` writes the active onboard slot (`02/0C` with profile byte 1..5) and verifies it
  by reading that slot back (`02/8C`). The encoding comes from the original project's protocol
  ledger and third-party Naga V2 Pro tools (one writes slot 1 and reads it back, another reports it
  survives a power cycle); neuron2 has not yet confirmed on hardware that the slot survives a
  replug, nor that the live profile is reloaded from it. To confirm on your mouse: `neuron2 bind
  set 0x40 f13 persist`, check `neuron2 bind slot 1` (or the slot named in the output), unplug and
  replug (or power-cycle) the mouse, then `neuron2 bind` and press the key. Undo with `neuron2 bind
  clear all persist`.
- Per-key lighting maps are volatile only, and only on devices with a custom-frame command.
- Lighting colours cannot be read back, so captured profiles carry no look.
- `adopt` needs a device that answers the Razer getters; its output is a best-effort definition.
- Library error messages still spell the old flag names; the command line rewrites them to the
  modifier words.
