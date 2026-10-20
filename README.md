# neuron2

Derivative of [neuron](https://github.com/worflor/neuron) by worflor

Control Razer devices from the command line and keep every setting in the device own
memory.

## Original project

neuron2 is derived from [worflor/neuron](https://github.com/worflor/neuron). The protocol
knowledge, device definitions and much of the code originate there. neuron2 keeps only the CLI
and splits it into smaller crates with fewer dependencies.

## Usage

```
neuron2                             # overview: devices and commands
neuron2 info                        # firmware, DPI, polling, brightness, battery
neuron2 dpi                         # bare command = current state
neuron2 dpi set 1600                # set, read back, verify
neuron2 dpi stages set 400 800 1600 active 2
neuron2 polling set 500
neuron2 brightness set 40
neuron2 light static ff8000
neuron2 light look save warm colour ff8000
neuron2 bind set 0x40 ctrl+s        # button -> key, written to the live profile
neuron2 bind set 0x40 ctrl+s persist  # ... and to the active onboard slot, both read back
neuron2 profile save work           # capture the device into a profile
neuron2 profile apply work
neuron2 catalogue keys
neuron2 catalogue keys all
neuron2 polling help                # verbs, arguments, modifier words, examples
neuron2 dpi set 1600 safe           # read-only: refuses the write
```

## Build and test

```
cargo test --workspace
.\validate.ps1 [-Mode lint|quick|full]
```

Tests cannot reach real hardware: the transport denies hardware under `cfg(test)`, and the
`n2-testkit` phantom bus is the only device source.

## License

GPL-3.0-or-later with the Neuron-Woflo exception; see `LICENSE.md`.
