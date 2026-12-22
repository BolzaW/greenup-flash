# Custom Firmware SDK (`custom_firmware/`)

> [!WARNING]
> **Developers & Advanced Users Only:** This build pipeline is strictly intended for developers and experienced users who fully understand AVR/embedded low-level patching, either to **audit how the official custom firmware (`V00.11.92`) is built** or to **create a new custom firmware variant**.
> Flashing a buggy or improperly linked firmware onto a 230 V / 32 A EVSE can **brick the station** or **cause hardware damage**.
> **If you only want to flash your charging station**, you do not need anything in this folder — simply use the standard `greenup-flash` tool as described in the [main README](../README.md).

Standalone, reproducible build pipeline for compiling surgical custom firmwares (ATmega2560) **from a user-supplied official `.hex` dump**, with zero `.S` assembly files or proprietary bytes committed to Git.

---

## Architecture Principles

1. **Zero proprietary code redistributed:**
   - No `.S`, `.hex`, `.elf`, or proprietary `.byte` dumps are committed to Git (enforced via `.gitignore`).
2. **On-the-fly base generation (`gen_base_asm.py`):**
   - On every build, `gen_base_asm.py` reads the official `.hex` supplied via `--ref` (verified by SHA-256), applies constant byte patches (`byte_patches`), injects trampoline hooks (`hooks`), and exports stock symbol addresses (`stock_symbols`) into `custom_firmware/build/<patch>/base_firmware.S` (git-ignored).
3. **Declarative, extensible patch manifests (`patches/<name>/patch.json`):**
   - Adding a hook, modifying a replacement slot, or creating a new custom firmware variant only requires creating or duplicating a folder under `custom_firmware/patches/`.
4. **Automated surgical audit (`audit_patch_integrity.py`):**
   - Automatically computes the exact complement of unpatched regions in `[0 .. source.size]` and verifies bit-for-bit that 100% of untouched Legrand code remains intact, every hook opcode is valid, Flash bounds stay below the bootloader, and the final SHA-256 is reproducible.

---

## Directory Layout

```text
custom_firmware/
├── README.md
├── .gitignore
├── patches/
│   ├── v01_19_02_to_v00_11_92/      # Current custom firmware (30 s TIC signal-loss SRAM reset + SRAM heap isolation)
│   │   ├── patch.json               # Declarative spec (hashes, hooks, slots, symbols)
│   │   ├── avr6_custom.xn           # Surgical ATmega2560 linker script
│   │   └── src/
│   │       ├── custom_state.h       # Custom variables in isolated SRAM (0x1398..0x13FF)
│   │       ├── tic_patch.cpp        # In-place Linky TIC parser (.patched_tic)
│   │       └── custom_commands.cpp  # Custom command handlers, 0.1 A PWM, telemetry (.custom_text)
│   ├── v01_19_02_to_v00_11_91/      # Previous custom firmware (kept for reproducibility & trampoline diff)
│   └── v01_19_02_to_v00_11_90/      # Legacy custom firmware (kept for reproducibility)
└── tools/
    ├── ihex.py                      # Intel HEX decoder and shared helpers
    ├── gen_base_asm.py              # Generates build/<patch>/base_firmware.S on the fly
    ├── build.py                     # Direct avr-g++/avr-gcc (-nostartfiles) build + audit
    ├── audit_patch_integrity.py     # Surgical integrity auditor driven by patch.json
    ├── export_patch.py              # Exports greenup-flash JSON manifest (+ bit-for-bit check)
    └── export_bsdiff.py             # BSDIFF40 generator/verifier for official firmwares
```

---

## Usage

From the repository root (`greenup-flash`):

```bash
# Build V00.11.92 from your official V01.19.02 dump and run the full integrity audit
python custom_firmware/tools/build.py \
  --patch v01_19_02_to_v00_11_92 \
  --ref /path/to/FirmwareBoardA-V01_19_02.hex

# Build + regenerate the differential JSON manifest used by greenup-flash
python custom_firmware/tools/build.py \
  --patch v01_19_02_to_v00_11_92 \
  --ref /path/to/FirmwareBoardA-V01_19_02.hex \
  --export patches/patch_v01_19_02_to_v00_11_92.json

# Export the direct trampoline upgrade manifest V00.11.91 -> V00.11.92 (after building both)
python custom_firmware/tools/export_patch.py \
  --patch v01_19_02_to_v00_11_92 \
  --ref custom_firmware/build/v01_19_02_to_v00_11_91/firmware_v001191.hex \
  --tgt custom_firmware/build/v01_19_02_to_v00_11_92/firmware_v001192.hex \
  --out patches/patch_v00_11_91_to_v00_11_92.json
```

### Toolchain Prerequisites
- Python 3.10+
- GNU AVR toolchain `avr-gcc 7.3.0-atmel3.6.1-arduino7` (`arduino:avr@1.8.3`), auto-detected from `%LOCALAPPDATA%\Arduino15`, `~/.arduino15`, `$PATH`, or `$AVR_GCC_BIN`.

---

## Creating a New Custom Firmware Version

You can build your own custom firmware variant (e.g. adding a bug fix, tweaking behavior, or adding new C++ modules) without touching the reference `v01_19_02_to_v00_11_92` patch.

### 1. Duplicate an existing patch directory

Create a new folder under `custom_firmware/patches/` (for example, `v01_19_02_to_v00_12_00`):

```bash
cp -r custom_firmware/patches/v01_19_02_to_v00_11_92 \
      custom_firmware/patches/v01_19_02_to_v00_12_00
```

### 2. Modify or add your `.cpp` source files

Edit existing files or add new `.cpp` / `.h` files inside `custom_firmware/patches/<your_patch>/src/`:

- **Section placement:**
  - Put appended functions in `.custom_code` (e.g. `__attribute__((section(".custom_code")))`) so the linker places them after the stock firmware (`0x24092`+) in `.custom_text`.
  - Put read-only strings in `.progmem.custom` and read them with far-PROGMEM helpers (`pgm_read_byte_far` / `pgm_get_far_address`), since `.custom_text` resides above the 64 KB Flash boundary.
  - Keep any in-place slot replacements inside their dedicated section (e.g. `.patched_tic` for `0x09E10..0x0AD12`) and make sure they fit within the slot size defined in `avr6_custom.xn`.
- **Linkage:** Declare every function targeted by an assembly hook in `patch.json` as `extern "C"` so its symbol name is not C++-mangled.
- **SRAM safety:** Store custom state variables in the isolated SRAM window (`0x1398`–`0x13FF`, see `src/custom_state.h`), strictly between stock `.bss` end (`0x1397`) and the shifted `__malloc_heap_start` (`0x1400`).
- **About banner:** If you modify `custom_commands.cpp`, consider updating `S_ABOUT_RESP` so `About?` identifies your custom build.

### 3. Update `patch.json`

Edit `custom_firmware/patches/<your_patch>/patch.json` to match your changes:

- **`name` & `description`**: Set your new patch name (matching the folder name) and description.
- **`sources`**: List every `.cpp` file under `src/` to compile, e.g.:
  ```json
  "sources": [
    "src/custom_commands.cpp",
    "src/tic_patch.cpp",
    "src/my_custom_fix.cpp"
  ]
  ```
- **`target.version` & `byte_patches`**: Pick a 6-digit custom version (conventionally `00XXXX`, e.g. `"001200"`) and update both `target.version` and the `byte_patches` entry at `0x237DC` so `SoftwareVersion?` reports your new version.
- **`linker_undefined_symbols`**: Add any new `extern "C"` entry-point symbol called from assembly hooks so `-Wl,--gc-sections` does not strip it.
- **`stock_symbols` & `hooks`**: If your C++ code calls additional stock functions or hooks new Flash offsets, declare their addresses in `stock_symbols` and trampoline instructions in `hooks` (with matching `verify` rules).
- **`target.expected_sha256`**: Remove this field (or set it to `null`) while iterating so `audit_patch_integrity.py` does not fail on the old SHA-256. Once your build is finalized, copy the printed SHA-256 back into `expected_sha256` to lock bit-for-bit reproducibility.

### 4. Build and audit your custom firmware

Run `build.py` pointing to your new patch folder and your official V01.19.02 dump:

```bash
python custom_firmware/tools/build.py \
  --patch v01_19_02_to_v00_12_00 \
  --ref /path/to/FirmwareBoardA-V01_19_02.hex
```

The script will:
1. Generate the ephemeral `custom_firmware/build/<your_patch>/base_firmware.S`.
2. Compile all `.cpp` files listed in `sources` with `avr-g++` (`-Os -flto`) and link them using `avr6_custom.xn`.
3. Output `custom_firmware/build/<your_patch>/firmware_v<version>.hex` along with its Flash/RAM footprint (`avr-size`) and SHA-256.
4. Run `audit_patch_integrity.py` to confirm all untouched stock regions are 100% identical, all hooks match, and Flash usage stays below `0x3C000`.

### 5. Export a differential patch or flash directly

- **Export a standalone differential JSON manifest** (zero proprietary bytes, shareable with others):
  ```bash
  python custom_firmware/tools/build.py \
    --patch v01_19_02_to_v00_12_00 \
    --ref /path/to/FirmwareBoardA-V01_19_02.hex \
    --export custom_firmware/build/v01_19_02_to_v00_12_00/patch_v01_19_02_to_v00_12_00.json
  ```
- **Flash your custom `.hex` to the station:**
  Because a locally modified build has a SHA-256 that differs from the built-in official whitelist, flash it using Level 3 expert mode:
  ```bash
  greenup-flash flash custom_firmware/build/v01_19_02_to_v00_12_00/firmware_v001200.hex --allow-unverified
  ```
  > [!NOTE]
  > Level 3 (`--allow-unverified`) still enforces ATmega2560 structural checks, bootloader region protection (`>= 0x3E000` rejected), and vital Legrand serial/bootloader markers before writing to Flash.
