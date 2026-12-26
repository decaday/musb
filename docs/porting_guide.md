# Porting Guide

This guide explains how to add support for new chips using MUSB.

## Known chips using MUSB IP

| Manufacturer             | Chips (not fully listed)         | IP             |
| ------------------------ | -------------------------------- | -------------- |
| Texas Instruments        | am335x,am1802, F2837xD, LM3S6911 | musb*          |
| Texas Instruments        | mspm0g5187, mspm0g511x           | musb std       |
| Texas Instruments        | am335x,am1802, F2837xD, LM3S6911 | musb std       |
| Allwinner(全志)          | F1C100S, F133                    | musb phy ip*   |
| SiFli (思澈)             | SF32LB52x                        | musb std + phy |
| beken (北科微 or 小博通) | beken725x                        | musb std       |
| essemi (东软载波微)      | ES32F027x                        | musb std       |
| jieli (杰理)             |                                  | musb*          |
| SPRD                     | sp7862                           | musb*          |
| MediaTek                 | MT6735                           | musb*          |
| Puya (普冉)              | py32f071, py32f403               | MUSBFSFC       |
| STC (姚永平)             | stc8, stc32, ai8051u             | MUSBFSFC       |

*: Further identification is needed

## Overview

`data/` contains the source YAML for register layouts and chip profiles. Run `musb-gen` when you change that YAML. A normal `musb` build selects the generated register code for the enabled `builtin-*` feature.

## Creating a New Profile

1. ##### **Identify Your Chip**

   - Registers start with POWER, FADDR (though not always at the beginning)
   - Most registers are 8-bit (some manufacturers group them into 32-bit, but it's usually clear they're composed of 8-bit registers)
   - An INDEX register exists, requiring setting before endpoint operations. EP0 registers are separate, other endpoints use TXCSRH, TXCSRL, RXCSRH, RXCSRL (or IN_CSR1, IN_CSR2, OUT_CSR1, OUT_CSR2)
   - Compare with [the standard register block](../data/blocks/peri_std.yaml) to confirm register similarity

2. ##### **Identify the MUSB IP**

   The MUSB family includes `MUSBMHDRC` (USB 2.0 Multi-Point Dual-Role Controller), `MUSBHSFC` (High/Full-Speed Function Controller) and `MUSBFSFC` (Full-Speed Function Controller).

   Most MUSB variants, including `MUSBMHDRC` and `MUSBHSFC`, share a similar device-mode register layout, though the available features vary by chip. For this driver, the main distinction is whether the chip uses the `MUSBFSFC` register layout.

   `MUSBFSFC` is typically used in full-speed, device-only peripherals. Check the following registers to identify it.

   - `TXMAXP` and `RXMAXP` (`INMAXP` and `OUTMAXP`) use 8-byte units. A 64-byte packet is encoded as `8`.
   - The DMA mode bit in `RXCSRH` (`OUTCSR2`) is bit 4 instead of bit 3.
   - `CSR0` is 8 bits wide, and `POWER` has no `SOFTCONN`, `HSENAB` or `HSMODE` bits.

   For `MUSBFSFC`, set `musbfsfc: true` in the YAML below.

3. ##### **Create Profile YAML**

   Create `data/profiles/my-chip.yaml` with `name: my-chip`. The name must match the filename stem and the suffix of `builtin-my-chip`. See the [existing profiles](../data/profiles) and the [profile schema](../musb-gen/src/schema.rs).

   ```yaml
   name: my-chip
   target: thumbv6m-none-eabi
   block: py32
   musbfsfc: true
   base_address: 0x40005c00
   fifo:
     type: fixed
     shared: true
   reg_bit_size:
     fifo: 8
     intr: 8
   endpoints:
     - type: rxtx
       max_packet_size: 64
     - type: rxtx
       max_packet_size: 64
     - type: rxtx
       max_packet_size: 128
     - type: rxtx
       max_packet_size: 128
     - type: rxtx
       max_packet_size: 128
     - type: rxtx
       max_packet_size: 128
   ```

   This example uses the PY32 register layout. Use the register block, endpoint limits, and base address for your chip. A fixed FIFO profile sets `shared` to indicate whether IN and OUT share a FIFO at the same endpoint number. A dynamic FIFO profile uses `type: dynamic` and `total_size` in bytes. Omit `base_address` when the HAL supplies the address.

4. ##### **Register Definitions**

   Each manufacturer's SVD or manual exhibits significant register name variations, despite functional consistency. This crate uses standard MUSB register names.

   `musb-gen` maintains the register descriptions in YAML and uses [yaml2pac](https://github.com/embedded-drivers/yaml2pac) to generate the register access code.

   The generator needs `yaml2pac` and `rustfmt` on `PATH`.

   ```shell
   cargo install --git https://github.com/embedded-drivers/yaml2pac
   rustup component add rustfmt
   ```

   These replacements are automatically generated from profile contents and can be used in register description YAML files.

   - **ENDPOINTS_NUM**

     `profile.endpoints.len()`

   - **FIFO_REG_BIT_SIZE**

     `profile.reg_bit_size.fifo`

     Note: This does not change the offset.

   - **INTR_REG_BIT_SIZE**

     `profile.reg_bit_size.intr`
     
     Note: This does not change the offset.

5. ##### **Register Patches**

   Use `patches` to replace the fieldset of a register already defined in the selected block. In the following example, `item` matches the register name in the block and `path` is relative to `data/fieldsets/`.

   ```yaml
   patches:
     - item: POWER
       path: vendor/POWER_my_chip.yaml
   ```

   To add a register or change its offset, edit the block definition under `data/blocks/`. The [SF32 block](../data/blocks/sf32_peri.yaml) extends `peri_std` with a vendor register.

## Add a builtin feature and generate the register code

Add `builtin-my-chip = []` to the root `Cargo.toml`.

Run this command from the repository root.

```shell
cargo run --locked --manifest-path musb-gen/Cargo.toml -- src/pac
```

The command regenerates `src/pac/profiles.rs` and each profile's `regs.rs` and `info.rs`. It also removes output directories for deleted or renamed profiles when they contain only those two generated files.

The [CI workflow](../.github/workflows/build.yml) discovers new profiles in `data/profiles/`. Set `target` in the YAML to select the Rust target for CI. The default is `thumbv7em-none-eabihf`. CI checks the `usb-device` driver for fixed FIFO profiles. The `readconf` profile is covered by the separate `musb-readconf` job.

## Integrate this crate into a HAL crate

#### Examples

[py32-hal/src/usb.rs · py32-rs/py32-hal](https://github.com/py32-rs/py32-hal/blob/main/src/usb.rs)

[sifli-rs/sifli-hal/src/usb.rs · OpenSiFli/sifli-rs](https://github.com/OpenSiFli/sifli-rs/blob/main/sifli-hal/src/usb.rs)

#### Instance

The USB drivers take a type that implements `MusbInstance`.

```rust
pub trait MusbInstance: 'static + Send + Sync {
    fn regs() -> regs::Usb;
}
```

If the profile includes `base_address`, `musb-gen` provides `musb::UsbInstance`. With the `embassy-usb-driver-impl` feature enabled, use it as the driver's type parameter.

```rust
let musb_driver = musb::MusbDriver::<musb::UsbInstance>::new();
```

When the profile omits `base_address`, implement `MusbInstance` in the HAL and return the address of its MUSB register block.

```rust
pub struct UsbInstance;
impl musb::MusbInstance for UsbInstance {
    fn regs() -> musb::regs::Usb {
        unsafe { musb::regs::Usb::from_ptr(0x4000_5c00 as *mut ()) }
    }
}
```

#### Driver

`MusbDriver` implements `embassy_usb_driver::Driver` when `embassy-usb-driver-impl` is enabled. The HAL handles platform-specific USB initialization before constructing the driver. See the [HAL examples](#examples).

## Then

Contribution back is welcome!
