<!--
-->

# neuron2

A CLI-only, onboard-only, finely split derivative of Neuron: control Razer devices from the
command line and keep every setting in the device own memory. No daemon, no GUI, no scripting.

What it does: DPI and DPI stages, polling rate, brightness, static lighting / saved looks /
per-key maps, and onboard button binds (a button -> a key, a mouse button, or a DPI step), all
bundled into named profiles. Windows (native HID) and Linux (hidraw).

## Layout

11 crates under `crates/`, dependencies pointing strictly downward:

```
n2-data -> n2-fs -> n2-wire -> n2-transport -> n2-device (incl. writes)
                                                      -> n2-lighting, n2-bindings -> n2-profile -> n2-cli
n2-testkit (dev only)
```

See `docs/INTERFACES.md` for the frozen cross-crate interfaces.

## Usage

```
neuron2 list                        # what is connected
neuron2 info                        # firmware, DPI, polling, brightness, battery
neuron2 dpi 1600                    # set, read back, verify
neuron2 dpi stages 400 800 1600 --active 2
neuron2 polling 500
neuron2 brightness 40
neuron2 light static ff8000
neuron2 light look save warm --colour ff8000
neuron2 bind set 0x40 ctrl+s        # button -> key, written to the device
neuron2 profile save work           # capture the device into a profile
neuron2 profile apply work
neuron2 --json dpi                  # one JSON document on stdout
neuron2 --safe dpi 1600             # read-only: refuses the write
```

Every write is verified by reading it back and the output reports what the device holds. See
`docs/CLI.md` for the full command reference, the `--json` shapes, Linux access and known limits.

## Build and test

```
cargo test --workspace
.\validate.ps1 [-Mode lint|quick|full]
```

Tests cannot reach real hardware: the transport denies hardware under `cfg(test)`, and the
`n2-testkit` phantom bus is the only device source.

## License

GPL-3.0-or-later with the Neuron-Woflo exception; see `LICENSE.md`.
