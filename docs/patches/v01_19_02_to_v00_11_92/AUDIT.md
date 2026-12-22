# Firmware Patch Security & Integrity Audit (`V01.19.02` → `V00.11.92`)

This document provides a complete technical and cryptographic audit of the differential firmware patch embedded in `greenup-flash` (`patches/patch_v01_19_02_to_v00_11_92.json`, plus direct trampoline upgrade manifest `patches/patch_v00_11_91_to_v00_11_92.json`) for the **ATmega2560** power-board microcontroller of the **Legrand Green'up Premium** EV charging station.

No proprietary manufacturer binary code is distributed in `greenup-flash`. The patch applies exclusively in memory to a user's legitimately extracted `V01.19.02` (or `V00.11.91`) Flash image after strict SHA-256 verification.

---

## 1. Cryptographic Identity

| Property | Value |
| :--- | :--- |
| **Target MCU** | Microchip / Atmel `ATmega2560` (`avr6`, 16 MHz, 256 KB Flash, 8 KB SRAM, 4 KB EEPROM) |
| **Source Firmware** | Official `V01.19.02` (`"011902"`) |
| **Source Size** | `147,602` bytes (`0x00000` – `0x24091`) |
| **Source SHA-256** | `830209a58f51c6e92db305cf4c8b3eb00d0e155b3d95c208623a29b8e62d65bd` |
| **Target Firmware** | Custom `V00.11.92` (`"001192"`) |
| **Target Size** | `152,980` bytes (`0x00000` – `0x25593`) |
| **Target SHA-256** | `fcde2b63439742500a917b8a5926564d2e1db881069a180d9b1002c70c9223bd` |
| **Patch Manifest (`V01.19.02` → `V00.11.92`)** | [`patches/patch_v01_19_02_to_v00_11_92.json`](../../../patches/patch_v01_19_02_to_v00_11_92.json) (`85` differential segments, `9,187` bytes) |
| **Trampoline Manifest (`V00.11.91` → `V00.11.92`)** | [`patches/patch_v00_11_91_to_v00_11_92.json`](../../../patches/patch_v00_11_91_to_v00_11_92.json) (`352` differential segments, `7,983` bytes) |

### Summary of Functional Changes in `V00.11.92`
1. **Lifetime EEPROM Counters over `Serial1` (`SessionCount?` & `TotalEnergy?`, new in `V00.11.92`):** Read-only on-demand queries handled inside `dispatch_custom_cmd()` (zero new hooks in stock code) reading the stock SRAM mirrors of EEPROM counters `g_session_count_0c65` (`0x0C65`, EEPROM `0x0105`) and `g_total_energy_0c61` (`0x0C61`, EEPROM `0x0337`, Wh), with a virgin-EEPROM `0xFFFFFFFF` → `0` safeguard.
2. **30-Second TIC Signal-Loss SRAM Cache Expiration (new in `V00.11.92`):** Automatically resets all cached Linky TIC measurements in SRAM (`0x0203`–`0x0219` and isolated `TicDomo` at `0x13A8`–`0x13F4`, plus `S_OVERLOAD_START`) and marks `S_TIC_DATA_VALID` (`0x13FE`) inactive after **`30,000 ms` (`30 s`)** without any Enedis checksum-certified TIC group. Prevents reporting stale voltage/power/energy readings to `greenup-link` (`TICInfo?` cleanly reports `TICInfo:AUCUN`) while tolerating transient interruptions, EMI glitches, or blocking BLE resets (`< 30 s`) without false alerts.
3. **Zero Side-Effect Stock Coexistence (new in `V00.11.92`):**
   - Updates `G_TIC_LAST_FRAME_TS` (`0x0C37`) strictly upon **checksum-certified** Enedis groups (eliminating false timestamp refreshes from floating-wire EMI noise).
   - Preserves stock `G_TIC_FRAME_SEEN` (`0x0C3B`) and `TICBaudDetectPending` (`0x02EF`) across signal loss so the stock front-panel 250 ms red-LED warning (`mainBackgroundProcess` @ `0x14528`) never freezes solid red and recovers immediately in any FSM state (`A`–`Z`).
   - Synchronizes isolated SRAM (`0x1398`–`0x13FF`) against `.bss`-backed `G_TIC_FRAME_SEEN == 0` to purge any warm-reboot (`Reset` / watchdog) residual values, and bounds three-phase `URMS1..3` fallback (`180..260 V`) consistently with single-phase mode.
4. **Hardware-Level SRAM Heap Isolation:** Shifts `avr-libc`'s `__malloc_heap_start` from `0x1398` to `0x1400` (`2`-byte `.data` patch at Flash `0x23829`) and stores all `103` bytes of custom state (`0x1398`–`0x13FE`) inside the isolated `0x1398`–`0x13FF` window strictly below the heap, leaving `3,584` contiguous bytes for heap + stack (`0x1400`–`0x21FF`).
5. **Reliable Enedis Linky TIC Decoding (Standard 9600 bps & Historic 1200 bps):** Replaces the stock blocking TIC parser (`0x09E10`–`0x0AD11`) with a bounded, glitch-tolerant parser supporting both hardware `USART3` and `Timer0`-sampled 9600 bps reception, strict Enedis frame checksum validation, and 30-second overload debouncing.
6. **Extended Smart-Grid Telemetry & Operating Modes (`Serial1`):** Non-intrusive on-demand supervisor commands (`TICInfo?`, `TICMode?`, `TICMode:0..4`, `About?`, `SessionCount?`, `TotalEnergy?`) exposing full meter telemetry, lifetime counters, and decoupling dynamic load shedding from off-peak (`HC/HP`) gating.
7. **High-Resolution 0.1 A Control Pilot PWM (`IEC 61851-1`):** Upgrades `Timer3` on `OC3A` (pin D5) to 16-bit Fast PWM at an exact `1,000.0 Hz` (`ICR3 = 1999`, prescaler `/8`), enabling `0.1 A` current-setpoint granularity (`CC:xx.y` / `CC?`) and a normative `6.0 A` (`10%`) minimum floor in both single- and three-phase.
8. **Simplified Local `UpdateAuth:` Maintenance Access:** Accepts any 5-digit numeric code (`UpdateAuth:00000`–`UpdateAuth:99999`) on the local wired `Serial1` supervisor interface to re-enter the bootloader for future updates or stock restoration.

---

## 2. Electrical Safety Guarantees (100% Untouched Stock Subsystems)

Out of the `147,602` bytes of stock `V01.19.02`, **`143,793` bytes (`97.42%`) are completely identical byte-for-byte** (`143,672` bytes across 12 contiguous untouched Flash zones, plus `121` matching bytes inside patched windows). Aside from replacing the isolated TIC parser slot (`3,842` bytes at `0x09E10`–`0x0AD11`), **only `80` bytes of surgical call/jump hooks, version characters, and `__malloc_heap_start`** are modified across the entire stock binary (`zero` new hooks added compared to `V00.11.91`).

Differential audit against `V01.19.02` confirms that **all safety-critical electrical and protection subsystems remain 100% untouched byte-for-byte**:

* **Interrupt Vector Table & Hardware Watchdog (`0x00000`–`0x000E3`, `setup()` @ `0x1A33A`):** All 57 hardware interrupt vectors, watchdog configuration, and fail-safe GPIO initialization are unmodified.
* **Power Contactors & Shunt-Trip Protection (`0x03774`–`0x038AF`, `0x03D3C`–`0x043B3`):** Contactor actuation, welded-contactor detection, emergency stop input handling, and fault latching (`State:R`, error codes `E:0001`–`E:0011`) are untouched.
* **Overcurrent & Mains Monitoring (`0x03376`, `0x035B6`–`0x03773`, `0x05F84`–`0x07409`):** True-RMS current sampling, real-time overcurrent trip logic (`E:0010` / `E:0011`), and 230 V mains loss detection are untouched.
* **IEC 61851-1 Control Pilot, Diode Check & Proximity Pilot (`0x02EB6`, `0x038B0`, `0x03BAC`):** CP voltage state sensing (+12 V / +9 V / +6 V / -12 V), EV diode-presence verification (`E:0009`), and PP resistor cable-ampacity decoding (`g_cable_capacity_0bf2`) are untouched.
* **T2S Socket Mechanical Lock & Power-On Self-Test (`0x03CEE`–`0x03E09`, `0x08098`):** Actuator locking/unlocking state verification (`E:0002`) and boot self-tests are untouched.
* **Hardware Current Ceilings & IEC 61851-1 Clamping:** `custom_calc_setpoint_and_pwm()` strictly enforces `min(station_rating, cable_capacity, 16A_cap_if_active, tic_limit, dip_or_modbus_or_supervisor_limit)` and clamps the PWM output to the normative `6.0 A` (`10%` duty cycle) minimum floor.
* **SRAM Heap Isolation (`0x1398`–`0x13FF`):** Custom state uses `103` bytes (`0x1398`–`0x13FE`) strictly between stock `.bss` end (`0x1397`) and the shifted `__malloc_heap_start` (`0x1400`), leaving `3,584` contiguous bytes (`0x1400`–`0x21FF`) managed cleanly by `avr-libc` with its stock `__malloc_margin = 128` bytes.
* **Bootloader Preservation (`>= 0x3E000`):** Neither the patch nor `greenup-flash` ever modifies the `8 KB` bootloader region (`0x3E000`–`0x3FFFF`).

---

## 3. High-Level Memory Map of Modifications

All **85 segments** in `patches/patch_v01_19_02_to_v00_11_92.json` map into **12 logical blocks** (zero unaccounted bytes):

| Flash Address Range | Span (Bytes) | JSON Segments | Modified Bytes | Category & Purpose |
| :--- | ---: | :---: | ---: | :--- |
| `0x09944` – `0x09947` | 4 | `#01` (1) | 4 | **Hook #1:** Entry trampoline (`JMP 0x24DD0`) in setpoint/PWM routine → `custom_calc_setpoint_and_pwm()` |
| `0x09D04` – `0x09D07` | 4 | `#02`–`#03` (2) | 3 | **Hook #2:** 10 s TIC/PWM refresh (`CALL 0x24FDC`) → `custom_refresh_10s()` |
| `0x09E10` – `0x0AD11` | 3,842 | `#04`–`#72` (69) | 3,729 | **In-place TIC Slot (`.patched_tic`):** Replaces stock TIC parser with `parse_tic()` (`0x09E10`–`0x09E37` prologue matches stock) |
| `0x0B216` – `0x0B21D` | 8 | `#73`–`#74` (2) | 7 | **Hook #3:** Supervisor `CC?` query (`CALL 0x25194` + `JMP 0x0B0AA`) → `custom_handle_cc_query()` |
| `0x0BEB8` – `0x0BEC9` | 18 | `#75`–`#76` (2) | 16 | **Hook #4:** Supervisor `X?` fallback (`CALL 0x248DC` + `JMP 0x0B0AA` + NOPs) → `dispatch_custom_cmd()` |
| `0x0C15A` – `0x0C163` | 10 | `#77`–`#78` (2) | 9 | **Hook #5:** Supervisor `CC:` setter (`CALL 0x24FEC` + `JMP 0x0BF46`) → `custom_handle_cc_set()` |
| `0x0E15C` – `0x0E165` | 10 | `#79` (1) | 10 | **Hook #6:** Supervisor `UpdateAuth:` (`CALL 0x2487A` + `JMP 0x0BF46`) → `check_update_auth_5dig()` |
| `0x0ED9E` – `0x0EDAF` | 18 | `#80` (1) | 18 | **Hook #7:** Supervisor `X:` fallback (`CALL 0x248DC` + `JMP 0x0BF46` + NOPs) → `dispatch_custom_cmd()` |
| `0x1BCA8` – `0x1BCAF` | 8 | `#81` (1) | 8 | **Hook #8:** State `'C'` `CC:` trace (`CALL 0x251D6` + `JMP 0x1BD1A`) → `custom_print_final_cc()` |
| `0x237DC` – `0x237E1` | 6 | `#82`–`#83` (2) | 3 | **Version String (`.data` LMA):** Updates `"011902"` to `"001192"` (`V00.11.92`) |
| `0x23829` – `0x2382A` | 2 | `#84` (1) | 2 | **Heap Start (`.data` LMA):** Updates `__malloc_heap_start` from `0x1398` (`98 13`) to `0x1400` (`00 14`) |
| `0x24092` – `0x25593` | 5,378 | `#85` (1) | 5,378 | **Appended `.custom_text`:** Custom handlers (`4,452` B), `libgcc` math (`160` B), and `.progmem.custom` strings (`766` B) |

---

## 4. Published Source Code & Documentation

* **User-Friendly Feature Guide:** [`FEATURES.md`](./FEATURES.md)
* **Detailed Hook & Segment Map:** [`snippets/hooks_map.md`](./snippets/hooks_map.md)
* **Isolated SRAM State Layout:** [`custom_state.h`](../../../custom_firmware/patches/v01_19_02_to_v00_11_92/src/custom_state.h)
* **In-Place Linky TIC Parser (`.patched_tic`):** [`tic_patch.cpp`](../../../custom_firmware/patches/v01_19_02_to_v00_11_92/src/tic_patch.cpp)
* **Appended Handlers, 0.1 A PWM & Telemetry (`.custom_text`):** [`custom_commands.cpp`](../../../custom_firmware/patches/v01_19_02_to_v00_11_92/src/custom_commands.cpp)

---

## 5. Independent Verification Guide

Any auditor with a stock `V01.19.02` Intel HEX image (`v01_19_02.hex`, backed up from a station via `greenup-flash backup`) and standard GNU AVR binutils (`avr-gcc 7.3.0` / `arduino:avr@1.8.3`) can independently verify every modified byte.

### Step 1 — Apply the patch offline and verify SHA-256
```bash
greenup-flash patch v01_19_02.hex v00_11_92.hex
```
Convert both images to flat binary (stripping `0xFF` padding if needed) or inspect `greenup-flash` output to confirm:
* Input `V01.19.02` payload (`147,602` B) SHA-256: `830209a58f51c6e92db305cf4c8b3eb00d0e155b3d95c208623a29b8e62d65bd`
* Output `V00.11.92` payload (`152,980` B) SHA-256: `fcde2b63439742500a917b8a5926564d2e1db881069a180d9b1002c70c9223bd`

*(Applying `greenup-flash patch` onto a `V00.11.91` image with SHA-256 `fd6437f8345b1d93c4ad018266a44d91210d92c77624409e5dfc016137652037` via the embedded trampoline manifest produces the exact same `V00.11.92` binary and SHA-256.)*

### Step 2 — Disassemble the surgical hooks and custom code sections
```bash
# Inspect individual surgical hooks (example: Hook #1 at 0x09944 and Hook #3 at 0x0B216)
avr-objdump -I ihex -m avr6 -D --start-address=0x09944 --stop-address=0x09948 v00_11_92.hex
avr-objdump -I ihex -m avr6 -D --start-address=0x0B216 --stop-address=0x0B21E v00_11_92.hex

# Disassemble the replaced TIC parser slot (.patched_tic: 0x09E10..0x0AD12)
avr-objdump -I ihex -m avr6 -D --start-address=0x09E10 --stop-address=0x0AD12 v00_11_92.hex > tic_slot.asm

# Disassemble the appended custom code & libgcc helpers (0x24092..0x25296)
avr-objdump -I ihex -m avr6 -D --start-address=0x24092 --stop-address=0x25296 v00_11_92.hex > custom_text.asm

# Inspect the read-only PROGMEM string table (0x25296..0x25594)
avr-objcopy -I ihex -O binary --gap-fill 0xFF v00_11_92.hex v00_11_92.bin
hexdump -C -s 0x25296 -n 766 v00_11_92.bin
```

### Step 3 — Reference Toolchain & Compiler Flags
The injected C++ translation units (`tic_patch.cpp` and `custom_commands.cpp`) were compiled with **`avr-gcc 7.3.0-atmel3.6.1-arduino7`** (`arduino:avr@1.8.3`, target `ATmega2560 @ 16 MHz`) using:

```text
# Compilation flags (C++11 + LTO)
avr-g++ -c -g -Os -w -std=gnu++11 -fpermissive -fno-exceptions \
  -ffunction-sections -fdata-sections -fno-threadsafe-statics \
  -Wno-error=narrowing -flto -mmcu=atmega2560 -DF_CPU=16000000L

# Linker flags (custom section placement at 0x09E10 and __data_load_end = 0x24092)
avr-gcc -w -Os -g -flto -fuse-linker-plugin -Wl,--gc-sections -mmcu=atmega2560 \
  -nostartfiles -T avr6_custom.xn \
  -Wl,-u,parse_tic -Wl,-u,dispatch_custom_cmd -Wl,-u,custom_refresh_10s \
  -Wl,-u,check_update_auth_5dig -Wl,-u,custom_calc_setpoint_and_pwm
```
