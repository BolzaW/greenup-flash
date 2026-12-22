# Internal EEPROM Backup & Restore (`ATmega2560`, 4 KB)

`greenup-flash` backs up the **4 KB internal EEPROM** alongside Flash during every `backup` and `install-custom` run, and provides a dedicated `restore-eeprom` command for safe, verified restoration.

---

## Why EEPROM Matters

Unlike Flash (which holds only the firmware code), the ATmega2560 internal EEPROM stores station-specific persistent data that cannot be reconstructed from a firmware `.hex` file:

| Address Range | Content |
| :--- | :--- |
| `0x0000` – `0x0020` | Board identity (`Reference`, `SerialNumber`, `SoftwareVersion`, `HardwareVersion`, `WeekYearProduction`) |
| `0x0021` – `0x0104` | RS485/Modbus config, last session counters, calendar schedule, `OpMode`, `BLEEnabled`, `SideOption`, BLE auth/info strings |
| `0x0105` – `0x0324` | Lifetime `SessionCount` (`u32`) and 10-entry `SessionHistory` ring buffer (`540` bytes) |
| `0x0325` – `0x033B` | `BLELocked`, `SleepMode`, `CalendarCC`, `FaultCount`, factory current calibration floats (`CalibPh1..3`), `EnergyMeter`, lifetime `TotalEnergy` (`u32` Wh), `ModbusDLM` |
| `0x033C` – `0x0FFF` | Unused (`0xFF`) |

---

## Backup Format & Metadata

Running `backup` or `install-custom` reads the full 4,096-byte EEPROM **in the same bootloader session** (right before `avrdude` reads Flash) and writes:

- `backup_<ver>_<ts>.hex` — Trimmed application Flash (Intel HEX)
- `backup_<ver>_<ts>.eeprom.hex` — Full 4 KB internal EEPROM at base address `0x0000` (Intel HEX, per-line checksums)
- `backup_<ver>_<ts>.meta.json` — Verification receipt extended with optional fields:
  ```json
  {
    "eeprom_file": "backup_011902_20261222_120000.eeprom.hex",
    "eeprom_sha256": "<64-hex-sha256>"
  }
  ```

Legacy `.meta.json` receipts without `eeprom_file` / `eeprom_sha256` remain 100% valid.

Pass `--no-eeprom` to `greenup-flash backup` to skip reading EEPROM.

---

## Restoring an EEPROM Backup

`restore-eeprom` accepts **Intel HEX** (`.eeprom.hex`, `.hex`, `.eep`) and **raw binary** (`.bin`) files, and is strictly separated from `flash` and `rescue` so firmware updates never overwrite live counters, calibration, or station settings.

### CLI Usage

```bash
# Normal mode (running station: checks State:A and uses UpdateAuth)
greenup-flash restore-eeprom ./backups/backup_011902_YYYYMMDD_HHMMSS.eeprom.hex --port /dev/ttyUSB0

# Rescue mode (bricked/unbootable Flash: catch bootloader at cold boot via breaker OFF/ON)
greenup-flash restore-eeprom ./backups/backup_011902_YYYYMMDD_HHMMSS.eeprom.hex --port /dev/ttyUSB0 --rescue

# Expert override when restoring an EEPROM image with a different hardware identity
greenup-flash restore-eeprom other_board.eeprom.hex --port /dev/ttyUSB0 --allow-mismatch
```

### Interactive Wizard

Select **"Restore a 4 KB EEPROM backup (restore-eeprom)"** from the main wizard menu. The wizard automatically prioritizes `*eeprom*` files (`.eeprom.hex`, `.eep`, `.bin`) from `./backups/` and `.`, lets you pick **Normal** or **Rescue** bootloader entry, and asks for confirmation before writing.

*(Firmware selection prompts in `flash` and `rescue` automatically exclude `*.eeprom.hex` files to prevent selecting an EEPROM dump by mistake.)*

---

## Built-In Safety Protections

1. **Exact size validation:** Rejects any file whose decoded payload is not exactly `4,096` bytes.
2. **Pre-restore safety backup:** Always reads and saves the station's current EEPROM to `backups/eeprom_pre_restore_<ts>.eeprom.hex` before writing a single byte.
3. **Hardware identity cross-check:** Compares `Reference`, `SerialNumber`, `HardwareVersion`, and `WeekYearProduction` between the station and the file (`SoftwareVersion` is ignored). On mismatch:
   - Interactive TTY: prints a loud warning and requires typing `RESTORE` in uppercase.
   - Non-interactive CLI: aborts without touching EEPROM unless `--allow-mismatch` is passed.
4. **Diff-only programming:** Only contiguous byte ranges that differ from the current EEPROM are sent to `CMD_PROGRAM_EEPROM_ISP` (max `64` bytes per frame), minimizing write cycles and programming time. If the EEPROM already matches, nothing is written.
5. **Mandatory post-write verification:** Reads back the entire 4 KB EEPROM and verifies an exact SHA-256 match against the input image before exiting the bootloader (`CMD_LEAVE_PROGMODE_ISP`).

---

## Native STK500v2 Protocol (No `avrdude` Dependency)

The Legrand ATmega2560 bootloader has an **asymmetric address quirk** between EEPROM read and EEPROM write:

| Bootloader Command | Internal Handling | `CMD_LOAD_ADDRESS` Argument Required |
| :--- | :--- | :--- |
| `CMD_READ_EEPROM_ISP` (`0x16`) | Uses `EEAR = (uint16_t)address` directly (no `>> 1`) | `byte_addr >> 1` (even-aligned) |
| `CMD_PROGRAM_EEPROM_ISP` (`0x15`) | Uses `ee_addr = (uint16_t)(address >> 1)` | `byte_addr` (unshifted) |

Because `CMD_LOAD_ADDRESS` shifts left by 1 for both commands, standard `avrdude -U eeprom:w:...` fails verification against the stock Legrand bootloader. `greenup-flash` implements both commands natively in `src/eeprom.rs` and `src/bootloader_debug.rs` with full readback verification.
