# MUSB

[![Crates.io][badge-license]][crates]
[![Crates.io][badge-version]][crates]

[badge-license]: https://img.shields.io/crates/l/musb?style=for-the-badge
[badge-version]: https://img.shields.io/crates/v/musb?style=for-the-badge
[crates]: https://crates.io/crates/musb

musb(Mentor USB) Registers and `embassy-usb-driver` , `usb-device` Implementation.

The `MUSBMHDRC` (musb) is a USB 2.0 Multi-Point, Dual-Role Controller designed by Mentor Graphics Corp. Other MUSB variants include  `MUSBFSFC` and `MUSBHSFC`. MUSB controllers are widely used in microcontrollers and SoCs from TI, MediaTek, Puya, Allwinner, and others.

## Quick Start

These built-in profiles are used via Cargo features (see below), with only one selectable:

- `builtin-py32f07x` (py32m070, py32f071, py32f072)

- `builtin-py32f403`

- `builtin-sf32lb52x`

- `builtin-wb32fq95` (WB32FQ95xx)

- `builtin-mspm0g518x`

- `builtin-std-8bep-2048` (8 bidirectional endpoints, 2048K FIFO size in total, without instance)

Add musb to your `Cargo.toml`:

```toml
[dependencies]
musb = { version = "0.3.0", features = ["builtin-std-8bep-2048"] }
```

Enable `builtin-std-8bep-2048` to use the standard profile. This profile has no base address, so provide your own `MusbInstance` as described in the [Porting Guide](docs/porting_guide.md).

If your chip is not included, you'll need to create a new profile. Refer to the [Porting Guide](docs/porting_guide.md) for more details.

## Features

`embassy-usb-driver-impl`: Enables [embassy-usb-driver](https://crates.io/crates/embassy-usb-driver) implementation.

`embassy-time`: With `embassy-usb-driver-impl`, implements remote wakeup (it times the resume signalling).

`usb-device-impl`: Enables [usb-device](https://crates.io/crates/usb-device) implementation.

**Note:** Only one of these two implementations can be enabled at a time.

`builtin-xxxx` selects a profile and its checked-in register code. Enable exactly one.

`defmt`, `log`: Enables debug logging.

## Examples

hal example: [py32-hal/src/usb.rs](https://github.com/py32-rs/py32-hal/blob/main/src/usb.rs) , [sifli-rs/sifli-hal/src/usb.rs](https://github.com/OpenSiFli/sifli-rs/blob/main/sifli-hal/src/usb.rs)

embassy-usb: [py32-hal/examples/py32f072](https://github.com/py32-rs/py32-hal/tree/main/examples/py32f072) , [sifli-rs/examples/sf32lb52x](https://github.com/OpenSiFli/sifli-rs/tree/main/examples/sf32lb52x)

usb-device: [py32-hal/examples/usbd-f072](https://github.com/py32-rs/py32-hal/tree/main/examples/usbd-f072)

## Porting

Refer to the [Porting Guide](docs/porting_guide.md) for more details.

You can also refer to this blog (in Chinese): [PY32的musb(Mentor USB)的Rust支持 - Decaday](https://decaday.github.io/blog/py32-musb/)

## Contribution

If you have any questions or uncertainties, feel free to create an Issue or start a Discussion.

## TODOs

- Non-indexed endpoint register support (0x100+) for non-MUSBFSFC cores
- Dual packet buffer
- HS mode
- Other Chips
- Host mode / OTG

## License

This project is under Apache License, Version 2.0 ([LICENSE](LICENSE) or <http://www.apache.org/licenses/LICENSE-2.0>).

#### Acknowledgements

This repo references the MUSB port implementation in [CherryUSB](https://github.com/sakumisu/CherryUSB) for certain aspects.
