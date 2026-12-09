# Firmware Patch Security & Integrity Audit (`V01.19.02` → `V00.11.90`)

This document provides a complete technical and cryptographic audit of the differential firmware patch embedded in `greenup-flash` (`patches/patch_v01_19_02_to_v00_11_90.json`) for the **ATmega2560** power-board microcontroller of the **Legrand Green'up Premium** EV charging station.

No proprietary manufacturer binary code is distributed in `greenup-flash`. The patch applies exclusively in memory to a user's legitimately extracted `V01.19.02` Flash image after strict SHA-256 verification.

---

## 1. Cryptographic Identity

| Property | Value |
| :--- | :--- |
| **Target MCU** | Microchip / Atmel `ATmega2560` (`avr6`, 16 MHz, 256 KB Flash, 8 KB SRAM, 4 KB EEPROM) |
| **Source Firmware** | Official `V01.19.02` (`"011902"`) |
| **Source Size** | `147,602` bytes (`0x00000` – `0x24091`) |
| **Source SHA-256** | `830209a58f51c6e92db305cf4c8b3eb00d0e155b3d95c208623a29b8e62d65bd` |
| **Target Firmware** | Custom `V00.11.90` (`"001190"`) |
| **Target Size** | `152,654` bytes (`0x00000` – `0x2544D`) |
| **Target SHA-256** | `03cafa3a5f2fb05f1997f8afc49525f0c010f6e2c4163e18538b3323b3c43941` |
| **Patch Manifest** | [`patches/patch_v01_19_02_to_v00_11_90.json`](../../../patches/patch_v01_19_02_to_v00_11_90.json) (`97` differential segments) |

### Summary of Functional Changes in `V00.11.90`
1. **Reliable Enedis Linky TIC Decoding (Standard 9600 bps & Historic 1200 bps):** Replaces the stock blocking TIC parser (`0x09E10`–`0x0AD11`) with a bounded, glitch-tolerant parser supporting both hardware `USART3` and `Timer0`-sampled 9600 bps reception, strict Enedis frame checksum validation, and 30-second overload debouncing.
2. **Extended Smart-Grid Telemetry & Operating Modes (`Serial1`):** Adds non-intrusive on-demand supervisor commands (`TICInfo?`, `TICMode?`, `TICMode:0..4`, `About?`) to expose full meter telemetry (per-phase voltages, currents, apparent power, import/export energy indexes, tariff status) without spamming `Serial1` spontaneously, and decouples dynamic load shedding from off-peak (`HC/HP`) gating when desired.
3. **High-Resolution 0.1 A Control Pilot PWM (`IEC 61851-1`):** Upgrades `Timer3` on `OC3A` (pin D5) to 16-bit Fast PWM at an exact `1,000.0 Hz` (`ICR3 = 1999`, prescaler `/8`), enabling `0.1 A` current-setpoint granularity (`CC:xx.y` / `CC?`) for solar-surplus and dynamic load management while preserving legacy integer compatibility.
4. **Simplified Local `UpdateAuth:` Maintenance Access:** Accepts any 5-digit numeric code (`UpdateAuth:00000`–`UpdateAuth:99999`) on the local wired `Serial1` supervisor interface to re-enter the bootloader for future updates or stock restoration.

---

## 2. Electrical Safety Guarantees (100% Untouched Stock Subsystems)

Out of the `147,602` bytes of stock `V01.19.02`, **`143,815` bytes (`97.43%`) are completely identical byte-for-byte** (`143,674` bytes across 11 contiguous untouched Flash zones, plus `141` matching bytes inside patched windows). Aside from replacing the isolated TIC parser slot (`3,842` bytes at `0x09E10`–`0x0AD11`), **only `79` bytes of surgical call/jump hooks and version characters** are modified across the entire stock binary.

Differential audit against `V01.19.02` confirms that **all safety-critical electrical and protection subsystems remain 100% untouched byte-for-byte**:

* **Interrupt Vector Table & Hardware Watchdog (`0x00000`–`0x000E3`, `setup()` @ `0x1A33A`):** All 57 hardware interrupt vectors, watchdog configuration, and fail-safe GPIO initialization are unmodified.
* **Power Contactors & Shunt-Trip Protection (`0x03774`–`0x038AF`, `0x03D3C`–`0x043B3`):** Contactor actuation, welded-contactor detection, emergency stop input handling, and fault latching (`State:R`, error codes `E:0001`–`E:0011`) are untouched.
* **Overcurrent & Mains Monitoring (`0x03376`, `0x035B6`–`0x03773`, `0x05F84`–`0x07409`):** True-RMS current sampling, real-time overcurrent trip logic (`E:0010` / `E:0011`), and 230 V mains loss detection are untouched.
* **IEC 61851-1 Control Pilot, Diode Check & Proximity Pilot (`0x02EB6`, `0x038B0`, `0x03BAC`):** CP voltage state sensing (+12 V / +9 V / +6 V / -12 V), EV diode-presence verification (`E:0009`), and PP resistor cable-ampacity decoding (`g_cable_capacity_0bf2`) are untouched.
* **T2S Socket Mechanical Lock & Power-On Self-Test (`0x03CEE`–`0x03E09`, `0x08098`):** Actuator locking/unlocking state verification (`E:0002`) and boot self-tests are untouched.
* **Hardware Current Ceilings & IEC 61851-1 Clamping:** `custom_calc_setpoint_and_pwm()` strictly enforces `min(station_rating, cable_capacity, 16A_cap_if_active, tic_limit, dip_or_modbus_or_supervisor_limit)` and clamps the PWM output to the normative `6.0 A` (`10%` duty cycle) minimum floor.
* **SRAM Isolation (`0x1A00`–`0x1A65`):** Custom state uses `102` bytes in unused upper SRAM, well above stock `.bss` end (`0x1398`) and well below the hardware stack (`0x21FF`).
* **Bootloader Preservation (`>= 0x3E000`):** Neither the patch nor `greenup-flash` ever modifies the `8 KB` bootloader region (`0x3E000`–`0x3FFFF`).

---

## 3. High-Level Memory Map of Modifications

All **97 segments** in `patches/patch_v01_19_02_to_v00_11_90.json` map into **11 logical blocks** (zero unaccounted bytes):

| Flash Address Range | Span (Bytes) | JSON Segments | Modified Bytes | Category & Purpose |
| :--- | ---: | :---: | ---: | :--- |
| `0x09944` – `0x09947` | 4 | `#01` (1) | 4 | **Hook #1:** Entry trampoline (`JMP 0x24CC4`) in setpoint/PWM routine → `custom_calc_setpoint_and_pwm()` |
| `0x09D04` – `0x09D07` | 4 | `#02`–`#03` (2) | 3 | **Hook #2:** 10 s TIC/PWM refresh (`CALL 0x24ED0`) → `custom_refresh_10s()` |
| `0x09E10` – `0x0AD11` | 3,842 | `#04`–`#85` (82) | 3,708 | **In-place TIC Slot (`.patched_tic`):** Replaces stock TIC parser with `parse_tic()` (`0x09E10`–`0x09E37` prologue matches stock) |
| `0x0B216` – `0x0B21D` | 8 | `#86`–`#87` (2) | 7 | **Hook #3:** Supervisor `CC?` query (`CALL 0x25084` + `JMP 0x0B0AA`) → `custom_handle_cc_query()` |
| `0x0BEB8` – `0x0BEC9` | 18 | `#88`–`#89` (2) | 16 | **Hook #4:** Supervisor `X?` fallback (`CALL 0x2486C` + `JMP 0x0B0AA` + NOPs) → `dispatch_custom_cmd()` |
| `0x0C15A` – `0x0C163` | 10 | `#90`–`#91` (2) | 9 | **Hook #5:** Supervisor `CC:` setter (`CALL 0x24EDC` + `JMP 0x0BF46`) → `custom_handle_cc_set()` |
| `0x0E15C` – `0x0E165` | 10 | `#92` (1) | 10 | **Hook #6:** Supervisor `UpdateAuth:` (`CALL 0x2480A` + `JMP 0x0BF46`) → `check_update_auth_5dig()` |
| `0x0ED9E` – `0x0EDAF` | 18 | `#93` (1) | 18 | **Hook #7:** Supervisor `X:` fallback (`CALL 0x2486C` + `JMP 0x0BF46` + NOPs) → `dispatch_custom_cmd()` |
| `0x1BCA8` – `0x1BCAF` | 8 | `#94` (1) | 8 | **Hook #8:** State `'C'` `CC:` trace (`CALL 0x250C6` + `JMP 0x1BD1A`) → `custom_print_final_cc()` |
| `0x237DC` – `0x237E1` | 6 | `#95`–`#96` (2) | 4 | **Version String (`.data` LMA):** Updates `"011902"` to `"001190"` (`V00.11.90`) |
| `0x24092` – `0x2544D` | 5,052 | `#97` (1) | 5,052 | **Appended `.custom_text`:** Custom handlers (`4,180` B), `libgcc` math (`160` B), and `.progmem.custom` strings (`712` B) |

---

## 4. Published Source Code & Documentation

* **User-Friendly Feature Guide:** [`FEATURES.md`](./FEATURES.md)
* **Detailed Hook & Segment Map:** [`snippets/hooks_map.md`](./snippets/hooks_map.md)
* **Upper-SRAM State Layout:** [`custom_state.h`](../../../custom_firmware/patches/v01_19_02_to_v00_11_90/src/custom_state.h)
* **In-Place Linky TIC Parser (`.patched_tic`):** [`tic_patch.cpp`](../../../custom_firmware/patches/v01_19_02_to_v00_11_90/src/tic_patch.cpp)
* **Appended Handlers, 0.1 A PWM & Telemetry (`.custom_text`):** [`custom_commands.cpp`](../../../custom_firmware/patches/v01_19_02_to_v00_11_90/src/custom_commands.cpp)

---

## 5. Independent Verification Guide

Any auditor with a stock `V01.19.02` Intel HEX image (`v01_19_02.hex`, backed up from a station via `greenup-flash backup`) and standard GNU AVR binutils (`avr-gcc 7.3.0` / `arduino:avr@1.8.3`) can independently verify every modified byte.

### Step 1 — Apply the patch offline and verify SHA-256
```bash
greenup-flash patch v01_19_02.hex v00_11_90.hex
```
Convert both images to flat binary (stripping `0xFF` padding if needed) or inspect `greenup-flash` output to confirm:
* Input `V01.19.02` payload (`147,602` B) SHA-256: `830209a58f51c6e92db305cf4c8b3eb00d0e155b3d95c208623a29b8e62d65bd`
* Output `V00.11.90` payload (`152,654` B) SHA-256: `03cafa3a5f2fb05f1997f8afc49525f0c010f6e2c4163e18538b3323b3c43941`

### Step 2 — Disassemble the surgical hooks and custom code sections
```bash
# Inspect individual surgical hooks (example: Hook #1 at 0x09944 and Hook #3 at 0x0B216)
avr-objdump -I ihex -m avr6 -D --start-address=0x09944 --stop-address=0x09948 v00_11_90.hex
avr-objdump -I ihex -m avr6 -D --start-address=0x0B216 --stop-address=0x0B21E v00_11_90.hex

# Disassemble the replaced TIC parser slot (.patched_tic: 0x09E10..0x0AD12)
avr-objdump -I ihex -m avr6 -D --start-address=0x09E10 --stop-address=0x0AD12 v00_11_90.hex > tic_slot.asm

# Disassemble the appended custom code & libgcc helpers (0x24092..0x25186)
avr-objdump -I ihex -m avr6 -D --start-address=0x24092 --stop-address=0x25186 v00_11_90.hex > custom_text.asm

# Inspect the read-only PROGMEM string table (0x25186..0x2544E)
avr-objcopy -I ihex -O binary --gap-fill 0xFF v00_11_90.hex v00_11_90.bin
hexdump -C -s 0x25186 -n 712 v00_11_90.bin
```

### Step 3 — Reference Toolchain & Compiler Flags
The injected C++ translation units (`tic_patch.cpp` and `custom_commands.cpp`) were compiled with **`avr-gcc 7.3.0-atmel3.6.1-arduino7`** (`arduino:avr@1.8.3`, target `ATmega2560 @ 16 MHz`) using:

```text
# Compilation flags (C++11 + LTO)
avr-g++ -c -g -Os -w -std=gnu++11 -fpermissive -fno-exceptions \
  -ffunction-sections -fdata-sections -fno-threadsafe-statics \
  -Wno-error=narrowing -flto -mmcu=atmega2560 -DF_CPU=16000000L

# Linker flags (custom section placement at 0x09E10 and __data_load_end = 0x24092)
avr-gcc -Os -g -flto -fuse-linker-plugin -Wl,--gc-sections -mmcu=atmega2560 \
  -T avr6_custom.xn -Wl,--allow-multiple-definition \
  -Wl,-u,parse_tic -Wl,-u,dispatch_custom_cmd -Wl,-u,custom_refresh_10s \
  -Wl,-u,check_update_auth_5dig -Wl,-u,custom_calc_setpoint_and_pwm
```
