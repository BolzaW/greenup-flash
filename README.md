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

> **Cross-platform Rust CLI & interactive wizard to safely back up, patch in memory, and flash the ATmega2560 power board firmware of Legrand Green'up Premium EV charging stations — without ever redistributing any proprietary Legrand bytes.**

---

## 🎯 Key Features

- **Zero proprietary code redistributed**: Open-source patches are embedded as differential JSON manifests (`patches/*.json`) and applied locally onto your own station dump.
- **Dual SHA-256 cryptographic lock**: Strict SHA-256 verification of the source firmware before patching **and** of the reconstructed binary before writing to Flash.
- **3-level trust model & AVR/Legrand sanity checks (`flash`)**:
  - *Level 1 (Whitelist)*: Verified official Legrand firmwares (and future frozen custom builds) are allowed directly.
  - *Level 2 (Authenticated local backup)*: Every `backup` / `install-custom` dump creates a `.meta.json` receipt bound to the station's serial number and SHA-256, allowing you to re-flash your own legitimate backup on the same station even if its version isn't whitelisted yet.
  - *Level 3 (CLI expert `--allow-unverified`)*: Explicit flag outside the wizard with AVR ATmega2560 reset-vector, bootloader-protection (`< 0x3E000`), and vital Legrand UART recovery marker checks plus `FLASH` confirmation.
- **Automatic timestamped backups**: Every `install-custom` operation dumps the original Flash into `./backups/` first (git-ignored).
- **Hardware & OS safety**: Refuses to enter bootloader unless the station is completely idle (`State:A`, vehicle unplugged) and checks `/proc/<pid>/fd` on Linux to prevent serial port collisions with background services (`greenup-link`, Java stack).
- **Bilingual Interactive Wizard (EN / FR)**: Launch `greenup-flash` with no arguments for a guided Clonezilla-style menu, or use direct CLI subcommands.

---

## 🔍 Patch Security Audit & Transparency (`V01.19.02` → `V00.11.90`)

Never flash opaque bytes onto a 230 V / 32 A EVSE without knowing what they do. The custom patch is fully documented and independently auditable:

- **97.43% untouched:** Out of `147,602` bytes in stock `V01.19.02`, **`143,815` bytes remain 100% identical** — including all electrical protection routines (IEC 61851-1 CP/PP state machine, contactor & shunt-trip interlocks, overcurrent/RCD/earth checks, thermal monitoring, watchdog, and the STK500v2 bootloader at `>= 0x3E000`).
- **Feature Overview:** [`docs/patches/v01_19_02_to_v00_11_90/FEATURES.md`](docs/patches/v01_19_02_to_v00_11_90/FEATURES.md) (high-level guide to `About?`, `TICInf?`, `TICMode:0..4`, `0.1 A` `CC:` setpoints, and Linky TIC Standard fix).
- **Full Audit Report:** [`docs/patches/v01_19_02_to_v00_11_90/AUDIT.md`](docs/patches/v01_19_02_to_v00_11_90/AUDIT.md) (cryptographic hashes, untouched subsystem guarantees, compiler flags, and `avr-objdump` verification commands).
- **Hook & Segment Map:** [`docs/patches/v01_19_02_to_v00_11_90/snippets/hooks_map.md`](docs/patches/v01_19_02_to_v00_11_90/snippets/hooks_map.md) (every single one of the 98 JSON segments accounted for).
- **Exact C++ Source Code:** [`tic_patch.cpp`](docs/patches/v01_19_02_to_v00_11_90/snippets/tic_patch.cpp), [`custom_commands.cpp`](docs/patches/v01_19_02_to_v00_11_90/snippets/custom_commands.cpp), [`custom_state.h`](docs/patches/v01_19_02_to_v00_11_90/snippets/custom_state.h).

---

## 🛠️ Prerequisites & Build from Source

- **Rust** (2024 edition, `rustc >= 1.85`)
- **`avrdude` >= 6.3** in `PATH` (or passed via `--avrdude-path`, or placed alongside the executable on Windows)
- Core protocol & driver crates (`greenup-protocol`, `greenup-driver`) are fetched automatically by Cargo from [`BolzaW/greenup-link`](https://github.com/BolzaW/greenup-link) (`v2.0.0`).

---

## 🚀 Usage (Interactive Wizard & CLI)

```bash
# Launch the interactive bilingual wizard (EN / FR)
./greenup-flash
./greenup-flash --lang en

# Show CLI help
cargo run -- --help

# Diagnose a connected station and check patch compatibility
cargo run -- info --port /dev/ttyUSB0

# Back up the current Flash via STK500v2 bootloader into ./backups/
cargo run -- backup --port /dev/ttyUSB0

# Full rigid pipeline: info -> bootloader -> backup -> update (if 1.17.77/1.18.10) -> custom patch -> info -> bootloader -> flash
cargo run -- install-custom --port /dev/ttyUSB0

# Flash a whitelisted firmware (or verified .meta.json backup) directly to the station
cargo run -- flash ./backups/backup_011902_YYYYMMDD_HHMMSS.hex --port /dev/ttyUSB0

# Apply an embedded custom patch locally on an official V01.19.02 .hex file
cargo run -- patch FirmwareBoardA-V01_19_02.hex patched_v00_11_90.hex

# Update an official .hex file locally (V01.17.77 or V01.18.10 -> V01.19.02 via embedded bsdiff)
cargo run -- update FirmwareBoardA-V01_18_10.hex FirmwareBoardA-V01_19_02.hex
```

### Cross-compiling for Raspberry Pi (`aarch64`)

```bash
cargo build --release --target aarch64-unknown-linux-gnu
```

---

## 📂 Repository Layout

```text
greenup-flash/
├── .cargo/config.toml        # Cross-compilation linker configuration (aarch64, etc.)
├── locales/                  # Embedded EN / FR translation files (locales/en.json, locales/fr.json)
├── patches/                  # Embedded custom JSON patches & official bsdiff deltas
├── backups/                  # Local timestamped Flash backups (.hex + .meta.json, git-ignored)
├── src/
│   ├── main.rs               # Entry point
│   ├── cli.rs                # CLI arguments & subcommands (clap)
│   ├── wizard.rs             # Guided multi-choice interactive wizard (dialoguer)
│   ├── i18n.rs               # Bilingual EN / FR support
│   ├── patch.rs              # Manifest loading, memory patching & dual SHA-256 verification
│   ├── bsdiff_update.rs      # Pure-Rust BSDIFF40 updater (V01.17.77 / V01.18.10 -> V01.19.02)
│   ├── whitelist.rs          # Official Legrand firmware SHA-256 whitelist
│   ├── firmware_trust.rs     # 3-level trust model, .meta.json receipts & AVR/Legrand sanity checks
│   ├── intel_hex.rs          # Intel HEX decoder/encoder (> 64 KB for ATmega2560)
│   ├── avrdude.rs            # avrdude detection, >= 6.3 version check, and execution
│   ├── auth.rs               # Bootloader session token calculation (CRC-16 hardware ID)
│   ├── bootloader_debug.rs   # STK500v2 bootloader diagnostic menu (--debug)
│   ├── serial_client.rs      # Synchronous serial client + Linux /proc/<pid>/fd conflict check
│   └── commands/             # Subcommand implementations (info, backup, install-custom, flash, patch, update)
└── Cargo.toml
```

---

## 🧩 Ecosystem

- **[`greenup-heart`](https://github.com/BolzaW/greenup-heart)** : ATmega2560 firmware reverse-engineering and surgical patches.
- **`greenup-flash`** *(this repo)* : Safe backup, zero-proprietary-bytes patching, and flashing utility.
- **[`greenup-link`](https://github.com/BolzaW/greenup-link)** : Raspberry Pi supervision gateway (REST API, MQTT, EVCC, Home Assistant).
- **`greenup-rapi`** : Alternative open-source OpenEVSE RAPI-compatible firmware.

---

## ⚖️ Legal Notice & Trademarks

- **Independence & Trademarks:** This project is an independent open-source utility, **not affiliated with, endorsed by, or approved by Legrand**. **Legrand®** and **Green'up™** are registered trademarks of their respective owners, referenced solely for hardware compatibility identification.
- **Legal Framework:** This project is developed and shared for study, interoperability, and error correction on legitimately owned hardware under **European Directive 2009/24/EC** (and Articles L.122-6-1 et seq. of the French Intellectual Property Code).
