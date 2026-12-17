# A4Tech Bloody W90 Linux Macro Programmer

A native Linux desktop GUI utility written in **Rust** (`eframe`/`egui`) for programming hardware macros directly into the onboard **512 KB SPI NOR flash** of the **A4Tech Bloody W90** gaming mouse (`VID 0x09da`, `PID 0x105c`) — without Windows or Wine.

> **Status:** Working prototype focused on mouse button macros assigned to **Mouse 4 (Back side button)**.

---

## Features

- **Direct Linux `/dev/hidraw` Transport:** Communicates via USB HID Feature Reports (`0x07`, 64 bytes) on Interface 2 without detaching the kernel mouse driver or requiring `libusb`.
- **Onboard 512 KB SPI Flash Programming:** Reads, sector-erases, and page-programs the mouse's internal Zbit `ZB25VQ40` SPI NOR flash (`JEDEC 5e 60 13`) directly over the USB-to-SPI bridge.
- **3 Trigger Modes:**
  - **Toggle:** Press once to start looping, press again to stop.
  - **Hold-to-Loop:** Repeats while held, stops immediately on release.
  - **One-Shot:** Executes the macro sequence once per press.
- **Mouse Button Macro Editor:** Supports Left, Right, Middle, Mouse 4 (Back), and Mouse 5 (Forward) with Click / Press / Release actions and configurable delays (`25–5000 ms`, automatically chaining delays `> 255 ms`).
- **Live Bytecode Disassembler:** Inspect the exact 16-bit VM instructions before flashing.
- **Safety Guards:**
  - Automatically backs up existing flash memory to `./backups/` before the first write.
  - Preserves existing built-in macros, RGB lighting data, and core button mappings (refuses to flash if core Left/Right/Middle mappings are ever invalid).

---

## Reverse-Engineered Protocol Overview

The Bloody W90 (`09da:105c`, USB Interface `2`) exposes a 64-byte HID Feature Report (`Report ID 0x07`) with two key subsystems:

1. **SPI Flash Passthrough (`0x07 0x21`):**
   - `0x9F`: Read JEDEC ID (`5e 60 13` — ZB25VQ40, 512 KB)
   - `0x03`: Read Data (`0x040000..0x0418FF`)
   - `0x06`: Write Enable (WREN)
   - `0x20`: 4 KB Sector Erase (`0x040000`, `0x041000`, …)
   - `0x02`: Page Program (32-byte chunks)
   - `0x05`: Read Status Register (WIP bit polling)
2. **MCU Config Block (`0x07 0x2F`, `0xE200..0xE63F`):**
   - `0xE200..0xE203`: Commit magic (`FF FF FF FF` while writing, `A4 A4 A4 A4` on commit)
   - `0xE204..0xE207`: 32-bit weighted word checksum (`lo = Σw`, `hi = Σ(idx * w)` over `MCU[0xE208..0xE621]` with `idx+4` and `SPI[0x040000..]` with `idx`)
   - `0xE268..0xE27B`: Physical button press/release action table (Mouse 4 at `0xE274..0xE277`: `03 B0` press, `2E 26` NOP or `2D 26` stop-on-release)
   - `0xE5F6..0xE621`: 16-bit word offset pointer table into SPI `0x040000`
3. **Macro VM Bytecode (16-bit little-endian `[param, opcode]`):**
   - `XX 25` / `XX 24`: Mouse button bitmask Down / Up (`01`=Left, `02`=Right, `04`=Middle, `08`=Back, `10`=Forward)
   - `XX 28`: Delay `XX` ms (`1..=255`)
   - `21 26`: Toggle loop header
   - `XX 1F`: Signed relative jump (`i8` word offset, e.g., `FE 1F` = `-2` instructions)
   - `2F 26`: Return / End of macro

---

## Requirements & Setup

### 1. Add Linux udev Rule (for non-root `/dev/hidraw` access)

```bash
echo 'SUBSYSTEM=="hidraw", ATTRS{idVendor}=="09da", ATTRS{idProduct}=="105c", MODE="0666"' \
  | sudo tee /etc/udev/rules.d/99-bloody-w90.rules
sudo udevadm control --reload-rules
sudo udevadm trigger
```

Unplug and replug the mouse once so the rule applies.

### 2. Build & Run

Requires the Rust toolchain (`cargo` / `rustc`).

```bash
git clone https://github.com/Windmarkk/A4TechBloodyMacro.git
cd A4TechBloodyMacro
cargo run --release
```

To run unit tests (macro compiler & bytecode verification):

```bash
cargo test
```

---

## Usage

1. Click **📥 Read from Mouse** to read the live SPI flash and verify the JEDEC ID (`5e 60 13`) and checksum. *(You can switch between **EN / TR** in the top-right corner.)*
2. Choose a trigger mode (**Toggle**, **Hold-to-Loop**, or **One-Shot**).
3. Add mouse button steps and configure delays (`>= 25 ms` recommended for stable hardware timing).
4. Click **⚡ Flash to Mouse (Mouse 4)** to flash the macro directly to the mouse's onboard memory.

---

## Roadmap

- [x] Target button selector (Mouse 4, Mouse 5, Middle Click, Right Click)
- [ ] Keyboard keycode macro steps (`XX 21` / `XX 20` opcodes)
- [x] Save & load macro presets (`.profile` files in `~/.config/bloody-linux/profiles/`)
- [ ] Multiple profile / Core support

## Disclaimer

This project was created through independent USB protocol reverse engineering and is not affiliated with A4Tech / Bloody. Use at your own risk — always keep a backup of your original mouse memory.
