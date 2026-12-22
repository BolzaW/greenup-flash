# ⚡ Greenup-Flash (`greenup-flash`)

[🇫🇷 Lire en Français](README.fr.md)

> [!CAUTION]
> ### ⚡ Critical Electrical Safety Warning & Disclaimer of Liability
>
> **Mains Voltage Danger (230 V / 400 V — up to 32 A):**
> Fatal electrical currents are present inside the charging station.
> - **All internal work MUST strictly be performed with the mains power OFF:** The power board's USB port is located inside the enclosure. Always turn OFF the upstream circuit breaker and verify the complete absence of voltage before opening the cover or plugging/unplugging the USB cable.
> - **Power ON ONLY with the cover closed:** Never energize the charging station with the enclosure open. Close and secure the cover before switching the circuit breaker back on to run `greenup-flash`, then switch the breaker OFF again before reopening the unit to remove the USB cable.
> - **Unplug any vehicle** before reading or writing Flash memory (`State:A` required).
>
> **Disclaimer of Liability, Warranty & "AS IS" Software:**
> - Modifying the original firmware **immediately voids the manufacturer warranty** and any product certification.
> - **PROVIDED "AS IS":** Under the [MIT License](LICENSE), this software and associated patches are provided **without warranty of any kind**, express or implied (including fitness for a particular purpose, safety, or reliability).
> - Under no circumstances shall the authors or contributors be held liable for any direct, indirect, incidental, or consequential damages (including electrical shock, electrocution, personal injury, fire, property damage, vehicle/battery damage, or loss of warranty). **You assume total and sole responsibility** for any operation performed on your hardware.

---

## ❓ What is greenup-flash?

**greenup-flash** was developed alongside the [`greenup-link`](https://github.com/BolzaW/greenup-link) project to let you **upgrade or downgrade the software of the ATmega2560** power board of Legrand Green'up Premium EV charging stations, safely and from any computer.

On top of that, it can apply a **corrective patch on top of the original Legrand code** (`V01.19.02` → `V00.11.92`, with direct upgrade from `V00.11.91`), fixing and extending the stock firmware — see the [feature overview](docs/patches/v01_19_02_to_v00_11_92/FEATURES.md) for details.

<p align="center">
  <img src="docs/images/screenshot_v1.0.0.webp" alt="greenup-flash v1.0.0 interactive wizard" width="700">
</p>

---

## 🎯 Key Features

- **Corrective patch of the Legrand firmware**: Fixes the Linky TIC Standard decoding and adds new functions (`About?`, `TICInfo?` with 30 s signal-loss SRAM cache expiration, `TICMode`, `SessionCount?`, `TotalEnergy?`, `0.1 A` current setpoints, SRAM heap isolation). The full list of modified functions is explained in the [**feature overview**](docs/patches/v01_19_02_to_v00_11_92/FEATURES.md).
- **Zero proprietary code redistributed**: Open-source patches are embedded as differential JSON manifests and applied locally onto your own station dump.
- **Double SHA-256 cryptographic lock**: Strict verification of the source firmware before patching **and** of the reconstructed binary before writing to Flash.
- **Verified firmware only**: Every firmware written to the station is checked and controlled beforehand (known official versions, your own authenticated backups, structural sanity checks) to prevent flashing any potentially corrupted or malicious software. The bootloader is never touched.
- **Automatic timestamped backups**: Every `install-custom` operation first dumps the original Flash into a local `backups/` folder, together with a receipt bound to your station.
- **Hardware & OS safety**: Refuses to enter the bootloader unless the station is completely idle (`State:A`, vehicle unplugged) and, on Linux, detects any background service already using the serial port (`greenup-link`, Java stack) to prevent collisions.
- **Bilingual Interactive Wizard (EN / FR)**: Launch `greenup-flash` with no arguments for a guided menu, or use the direct CLI subcommands.
- **Silent update check & CLI self-update**: On startup, the interactive wizard checks GitHub for a newer release and displays a single line if one is available (silent when offline or up to date). Run `greenup-flash self-update` to download, SHA-256 verify, and replace the binary in place.

---

## 📦 Download & Installation

### 1. Download the binary

Pre-built binaries are published on the [**Releases page**](https://github.com/BolzaW/greenup-flash/releases). Pick the archive matching your machine:

| Platform | Archive | Typical use |
| :--- | :--- | :--- |
| Windows 64-bit | `greenup-flash-<version>-windows-x64.zip` | Most PCs |
| Windows 32-bit | `greenup-flash-<version>-windows-x86.zip` | Older 32-bit PCs |
| Linux x86_64 | `greenup-flash-<version>-linux-x86_64.zip` | Desktop / laptop |
| Linux ARM 64-bit | `greenup-flash-<version>-linux-aarch64.zip` | Raspberry Pi 3/4/5, Pi Zero 2 W (64-bit OS) |
| Linux ARMv7 (legacy) | `greenup-flash-<version>-linux-armv7-legacy.zip` | Older 32-bit Raspberry Pi OS (e.g. Legrand Communication Kit) |
| macOS (Apple Silicon) | `greenup-flash-<version>-macos-arm64.zip` | Recent Macs (M1 / M2 / M3 / M4) |

Each release also provides a `SHA256SUMS.txt` file so you can verify your download.

### 2. `avrdude` dependency

`greenup-flash` relies on [**`avrdude`**](https://github.com/avrdudes/avrdude) (version **6.3 or newer**) to talk to the station's bootloader.

- **Windows:** `avrdude` is **already bundled inside the zip** (next to `greenup-flash.exe`). Nothing else to install: just unzip and run.
- **Linux:** install it with your package manager, for example:
  ```bash
  sudo apt install avrdude
  ```
- **macOS (Apple Silicon):** install it with Homebrew (`greenup-flash` automatically checks `/opt/homebrew/bin/avrdude` and `/usr/local/bin/avrdude`):
  ```bash
  brew install avrdude
  ```
  If downloaded via a browser, macOS Gatekeeper quarantines unsigned binaries; remove the quarantine attribute once before the first launch:
  ```bash
  chmod +x ./greenup-flash
  xattr -dr com.apple.quarantine ./greenup-flash
  ```
  *(Subsequent updates installed via `greenup-flash self-update` are not quarantined.)*
  You can also point to a custom location with `--avrdude-path <PATH>`.

### 3. Connect to the station

Connect the power board's **USB Type-A port** (located on the lower-left edge of the power board, between the DIN terminals and the current transformer) to your computer (see the safety warning above: **mains OFF** while opening the unit and plugging the cable, **cover closed** when powering on).

<p align="center">
  <img src="docs/images/usb_port_location.webp" alt="USB Type-A port location inside the Legrand Green'up Premium wallbox" width="700">
</p>

On Linux, your user must be allowed to access the serial port:
```bash
sudo usermod -aG dialout $USER   # then log out and back in
```
If `greenup-link` (or the Legrand Java service) is running on the same machine, stop it first (e.g. `sudo systemctl stop greenup-link`): `greenup-flash` detects it and refuses to run to avoid serial collisions.

---

## 🚀 Usage

`greenup-flash` can be used in two ways: the **interactive wizard** (recommended for most users) or **direct CLI commands**.

### 🧙 Interactive Wizard

Launch the program with no arguments (double-click `greenup-flash.exe` from a terminal, or run `./greenup-flash` on Linux):

```bash
./greenup-flash            # language auto-detected
./greenup-flash --lang en  # force English (or --lang fr)
```

A banner shows the embedded patches, the `avrdude` status and the safety reminder, then a menu lets you pick an action with the arrow keys and `Enter`:

| Menu entry | What it does |
| :--- | :--- |
| **Install custom firmware** | Full guided pipeline: reads the station, backs up the current firmware, updates it if needed, applies the custom patch and flashes it, with a final confirmation before any write. |
| **Diagnose station** | Reads the station identity, firmware version and state, and tells you which patch/update is compatible. |
| **Backup current firmware & EEPROM** | Dumps the station's Flash (`.hex`) and 4 KB internal EEPROM (`.eeprom.hex`) into `./backups/` with a verification receipt. |
| **Flash an authorized firmware** | Writes a verified firmware `.hex` file to the station. |
| **Patch an official `.hex` locally** | Applies the custom patch on a `V01.19.02` file, without any station connected. |
| **Update an official `.hex` locally** | Upgrades a `V01.17.77` / `V01.18.10` file to `V01.19.02`, without any station connected. |
| **Recover a bricked station at boot (rescue)** | Catches the STK500v2 bootloader at cold boot (without `UpdateAuth`) to verify identity via EEPROM and flash an official firmware or verified backup when the station no longer boots. |
| **Restore a 4 KB EEPROM backup** | Restores a `.eeprom.hex`, `.eep`, or `.bin` image via STK500v2 (diff-only write, pre-restore safety backup, identity cross-check, and full readback verification). |
| **Language** | Switches between English and French on the fly. |

The wizard lists the serial ports it finds and the `.hex` files available in the current folder and in `./backups/`, so you rarely have to type anything.

### ⌨️ Command Line (CLI)

All wizard actions are also available as direct subcommands (handy for scripts or remote SSH sessions). Run `greenup-flash --help` or `greenup-flash <command> --help` for details.

| Command | Description |
| :--- | :--- |
| `info [--port <PORT>]` | Diagnose the station and check patch compatibility. |
| `backup [--port <PORT>] [--out <FILE>] [--no-eeprom]` | Back up the current Flash (`.hex`) and 4 KB internal EEPROM (`.eeprom.hex`) into `./backups/` with its receipt (`--no-eeprom` skips EEPROM). |
| `install-custom [--port <PORT>]` | Full pipeline: info → backup (Flash + EEPROM) → update (if needed) → custom patch → flash → verification. |
| `flash <FIRMWARE.hex> [--port <PORT>]` | Flash a verified firmware (official version or your own backup). |
| `rescue <FILE.hex>` | **Emergency recovery:** catches the STK500v2 bootloader at cold boot (5 s window, no `UpdateAuth`), verifies identity via EEPROM when available, and flashes an official firmware or verified backup. |
| `restore-eeprom <FILE> [--rescue] [--allow-mismatch]` | Restore a 4 KB EEPROM image (`.eeprom.hex`, `.eep`, or `.bin`) using native STK500v2 diff-only writes with pre-restore backup and SHA-256 readback verification. See [`docs/EEPROM.md`](docs/EEPROM.md). |
| `patch <INPUT.hex> <OUTPUT.hex>` | Apply the custom patch locally on an official `V01.19.02` file. |
| `update <INPUT.hex> <OUTPUT.hex>` | Update an official `V01.17.77` / `V01.18.10` file to `V01.19.02` locally. |
| `self-update [--check] [--force]` | Check GitHub Releases and update the `greenup-flash` binary in place (SHA-256 verified against `SHA256SUMS.txt`). |

Common options: `--port <PORT>` (e.g. `COM3`, `/dev/ttyUSB0`; auto-detected if omitted), `--avrdude-path <PATH>`, and `--lang <fr|en>`.

```bash
# Diagnose the station
greenup-flash info --port /dev/ttyUSB0

# Back up the current firmware and 4 KB internal EEPROM
greenup-flash backup --port /dev/ttyUSB0

# Back up Flash only (skip EEPROM)
greenup-flash backup --port /dev/ttyUSB0 --no-eeprom

# Restore a 4 KB EEPROM backup (normal mode or cold-boot --rescue mode)
greenup-flash restore-eeprom ./backups/backup_011902_YYYYMMDD_HHMMSS.eeprom.hex --port /dev/ttyUSB0
greenup-flash restore-eeprom ./backups/backup_011902_YYYYMMDD_HHMMSS.eeprom.hex --port /dev/ttyUSB0 --rescue

# Install the custom firmware (guided pipeline with confirmation before writing)
greenup-flash install-custom --port /dev/ttyUSB0

# Restore one of your own backups
greenup-flash flash ./backups/backup_011902_YYYYMMDD_HHMMSS.hex --port /dev/ttyUSB0

# Emergency recovery of a bricked station (power-cycle breaker when prompted)
greenup-flash rescue ./backups/backup_011902_YYYYMMDD_HHMMSS.hex --port /dev/ttyUSB0

# Check for or install the latest greenup-flash release
greenup-flash self-update --check
greenup-flash self-update

# Offline operations (no station needed)
greenup-flash update FirmwareBoardA-V01_18_10.hex FirmwareBoardA-V01_19_02.hex
greenup-flash patch  FirmwareBoardA-V01_19_02.hex patched_v00_11_92.hex
```

---

## ↩️ How to go back

Installing the custom firmware is **never a one-way trip**. In every case, `greenup-flash` lets you return to your initial state:

- **Restore your backup:** every `install-custom` (and every `backup`) first saves your station's original firmware in `./backups/`. You can flash it back at any time with the wizard (*Flash an authorized firmware*) or `greenup-flash flash <your_backup.hex>`.
- **Downgrade to an official version:** `greenup-flash` can flash any known official Legrand version (provided you have its `.hex` file), so you can freely upgrade or downgrade between official releases.
- **Legrand tools can always flash over it:** the custom version number (`V00.11.92`) was **deliberately chosen lower than every official version**. Thanks to this, the official Legrand software — the **EV Charge** Bluetooth app as well as the **KitCom** software — always considers an official update newer and remains able to flash over the custom firmware.

---

## 🛠️ Development

For contributors and anyone who wants to build from source.

### Prerequisites

- **Rust** (2024 edition, `rustc >= 1.85`)
- **`avrdude` >= 6.3** in `PATH` (or passed via `--avrdude-path`) to talk to a real station
- The core protocol & driver crates (`greenup-protocol`, `greenup-driver`) are fetched automatically by Cargo from [`BolzaW/greenup-link`](https://github.com/BolzaW/greenup-link) (`v2.4.0`).

### Build & run

```bash
# Debug build and run the wizard
cargo run

# Run a subcommand from source
cargo run -- info --port /dev/ttyUSB0

# Optimized release build
cargo build --release
```

### Cross-compiling for Raspberry Pi (`aarch64`)

```bash
rustup target add aarch64-unknown-linux-gnu
cargo build --release --target aarch64-unknown-linux-gnu
```
Linker settings live in [`.cargo/config.toml`](.cargo/config.toml). The official release binaries (Linux x86_64 / aarch64 / ARMv7 legacy, Windows x64 / x86) are built by the GitHub Actions workflow [`release.yml`](.github/workflows/release.yml) when a `v*` tag is pushed.

### Tests & quality checks

```bash
cargo fmt --all -- --check
cargo clippy --all-targets -- -D warnings
cargo test
```
The same three checks run on every push and pull request through [`ci.yml`](.github/workflows/ci.yml).

---

## 🔍 Patch Security Audit & Transparency (`V01.19.02` → `V00.11.92`)

Never flash opaque bytes onto a 230 V / 32 A EVSE without knowing what they do. The custom patch is fully documented and independently auditable:

- **97.42% untouched:** Out of `147,602` bytes in stock `V01.19.02`, **`143,791` bytes remain 100% identical** — including all electrical protection routines (IEC 61851-1 CP/PP state machine, contactor & shunt-trip interlocks, overcurrent/RCD/earth checks, thermal monitoring, watchdog, and the STK500v2 bootloader at `>= 0x3E000`).
- **Feature Overview:** [`docs/patches/v01_19_02_to_v00_11_92/FEATURES.md`](docs/patches/v01_19_02_to_v00_11_92/FEATURES.md) (high-level guide to `About?`, `TICInfo?` with 30 s signal-loss SRAM reset, `TICMode:0..4`, `0.1 A` `CC:` setpoints, SRAM heap isolation, and Linky TIC Standard fix).
- **Full Audit Report:** [`docs/patches/v01_19_02_to_v00_11_92/AUDIT.md`](docs/patches/v01_19_02_to_v00_11_92/AUDIT.md) (cryptographic hashes, untouched subsystem guarantees, compiler flags, and `avr-objdump` verification commands).
- **Hook & Segment Map:** [`docs/patches/v01_19_02_to_v00_11_92/snippets/hooks_map.md`](docs/patches/v01_19_02_to_v00_11_92/snippets/hooks_map.md) (every single one of the 82 JSON segments accounted for).
- **Exact C++ Source Code:** [`tic_patch.cpp`](custom_firmware/patches/v01_19_02_to_v00_11_92/src/tic_patch.cpp), [`custom_commands.cpp`](custom_firmware/patches/v01_19_02_to_v00_11_92/src/custom_commands.cpp), [`custom_state.h`](custom_firmware/patches/v01_19_02_to_v00_11_92/src/custom_state.h).
- **Reproducible Custom Firmware Pipeline (Advanced / Developers):** [`custom_firmware/`](custom_firmware/README.md) contains the full Python + `avr-gcc` build and surgical audit pipeline to recompile the custom firmware locally from your own official `.hex` dump (or build your own custom variant).

---

## 🧩 Ecosystem

- **`greenup-flash`** *(this repo)*: Safe backup, zero-proprietary-bytes patching, and flashing utility. It is fully independent and **does not need `greenup-link`** to work.
- **[`greenup-link`](https://github.com/BolzaW/greenup-link)**: Raspberry Pi supervision gateway (REST API, MQTT, EVCC, Home Assistant).

> [!NOTE]
> **About `greenup-link`:** to take full advantage of the custom firmware (`0.1 A` current setpoints, Linky TIC telemetry, `TICMode`, etc.), `greenup-link` is recommended. It remains **entirely optional**: the custom firmware is fully standalone and stays backward-compatible with the official Legrand software.

---

## ⚖️ Legal Notice & Trademarks

- **Independence & Trademarks:** This project is an independent open-source utility, **not affiliated with, endorsed by, or approved by Legrand**. **Legrand®** and **Green'up™** are registered trademarks of their respective owners, referenced solely for hardware compatibility identification.
- **Legal Framework:** This project is developed and shared for study, interoperability, and error correction on legitimately owned hardware under **European Directive 2009/24/EC** (and Articles L.122-6-1 et seq. of the French Intellectual Property Code).
