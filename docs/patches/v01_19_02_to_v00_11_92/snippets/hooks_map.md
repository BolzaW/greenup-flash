# Surgical Hooks & Segment Map (`V01.19.02` → `V00.11.92`)

This document maps all **85 differential segments** in [`patches/patch_v01_19_02_to_v00_11_92.json`](../../../../patches/patch_v01_19_02_to_v00_11_92.json) to their exact AVR6 instructions, target C symbols, and safety properties.

---

## 1. Complete Hook & Patch Region Table

| Region / Hook | Byte Offset (Hex) | Window Length | Manifest Segment(s) | Injected Instruction(s) / Payload | Target Symbol & Source File | Functional Purpose & Safety Rationale |
| :--- | :--- | ---: | :---: | :--- | :--- | :--- |
| **Hook #1**<br>Setpoint & CP PWM | `0x09944` – `0x09947` | 4 B | `#01`<br>(4 diff B) | `jmp 0x24dd0` | `custom_calc_setpoint_and_pwm`<br>([`custom_commands.cpp`](../../../../custom_firmware/patches/v01_19_02_to_v00_11_92/src/custom_commands.cpp)) | Redirects entry of the stock setpoint/PWM calculation routine (`0x09944`) to our 0.1 A / 1 kHz `Timer3` implementation. Preserves all stock hardware, cable (PP), TIC, DIP, Modbus, and calendar current limits, plus the IEC 61851-1 `6.0 A` (`10%`) floor. |
| **Hook #2**<br>10 s TIC/PWM Refresh | `0x09D04` – `0x09D07` | 4 B | `#02`–`#03`<br>(3 diff B) | `call 0x24fdc` | `custom_refresh_10s`<br>([`custom_commands.cpp`](../../../../custom_firmware/patches/v01_19_02_to_v00_11_92/src/custom_commands.cpp)) | Replaces `call 0x09944` inside the 10-second dynamic load-shedding refresh loop (`0x09AFC` + `0x208`) so the station checks 30 s TIC signal-loss expiration, refreshes `TICMode` state, and updates CP PWM without emitting unsolicited telemetry frames. |
| **Slot `.patched_tic`**<br>Linky TIC Parser | `0x09E10` – `0x0AD11` | 3,842 B | `#04`–`#72`<br>(3,729 diff B) | `parse_tic()` + static helpers + `PROGMEM` labels + `0x00` padding (`0x0ABDE`–`0x0AD11`) | `parse_tic`<br>([`tic_patch.cpp`](../../../../custom_firmware/patches/v01_19_02_to_v00_11_92/src/tic_patch.cpp)) | Replaces the isolated legacy TIC parser (`0x09E10`–`0x0AD11`) in place without shifting any surrounding stock code (`0x09E10`–`0x09E37` shares the exact same 40-byte register-save prologue). Execution is bounded (`<= 25 ms`, max 4 groups per pass), feeds `wdr`, timestamps only checksum-valid groups, and expires stale TIC SRAM after `30 s` of signal loss. |
| **Hook #3**<br>`CC?` Query | `0x0B216` – `0x0B21D` | 8 B | `#73`–`#74`<br>(7 diff B) | `call 0x25194`<br>`jmp 0x0b0aa` | `custom_handle_cc_query`<br>([`custom_commands.cpp`](../../../../custom_firmware/patches/v01_19_02_to_v00_11_92/src/custom_commands.cpp)) | Formats the `CC?` supervisor response on `Serial1` as `CC:xx` (integer) or `CC:xx.y` (when a 0.1 A fractional setpoint is active), then jumps to the stock query cleanup epilogue (`0x0B0AA`). |
| **Hook #4**<br>`X?` Query Fallback | `0x0BEB8` – `0x0BEC9` | 18 B | `#75`–`#76`<br>(16 diff B) | `movw r24, r28`<br>`adiw r24, 0x2f`<br>`call 0x248dc`<br>`jmp 0x0b0aa`<br>`nop` × 3 | `dispatch_custom_cmd`<br>([`custom_commands.cpp`](../../../../custom_firmware/patches/v01_19_02_to_v00_11_92/src/custom_commands.cpp)) | Intercepts unrecognized `X?` queries (`TICInfo?`, `TICMode?`, `About?`, `SessionCount?`, `TotalEnergy?`) on `Serial1`. Any unknown query still emits the exact stock `Default:<query>` response via `sym_fn_1c808` before jumping to the stock epilogue (`0x0B0AA`). |
| **Hook #5**<br>`CC:` Setter | `0x0C15A` – `0x0C163` | 10 B | `#77`–`#78`<br>(9 diff B) | `movw r24, r14`<br>`call 0x24fec`<br>`jmp 0x0bf46` | `custom_handle_cc_set`<br>([`custom_commands.cpp`](../../../../custom_firmware/patches/v01_19_02_to_v00_11_92/src/custom_commands.cpp)) | Extends the `CC:` supervisor setter to accept both integer (`CC:16`) and fractional (`CC:14.5`, `CC:06,4`) currents in `[0.0 .. 63.0] A`. Immediately updates CP PWM if charging (`State` in `C`, `D`, `E`, `I`), otherwise stores the setpoint and returns via stock epilogue (`0x0BF46`). |
| **Hook #6**<br>`UpdateAuth:` Handler | `0x0E15C` – `0x0E165` | 10 B | `#79`<br>(10 diff B) | `movw r24, r14`<br>`call 0x2487a`<br>`jmp 0x0bf46` | `check_update_auth_5dig`<br>([`custom_commands.cpp`](../../../../custom_firmware/patches/v01_19_02_to_v00_11_92/src/custom_commands.cpp)) | Validates `UpdateAuth:<5 digits>` on `Serial1`, sets the stock bootloader arming flags (`0x0D9C = 0x11`, `0x0BD6 = 1`), replies `UpdateCodeOK`, and jumps to stock command epilogue (`0x0BF46`). Active only when the station is idle (`State:A` enforced by flasher/supervisor flow). |
| **Hook #7**<br>`X:` Command Fallback | `0x0ED9E` – `0x0EDAF` | 18 B | `#80`<br>(18 diff B) | `movw r24, r14`<br>`call 0x248dc`<br>`jmp 0x0bf46`<br>`nop` × 4 | `dispatch_custom_cmd`<br>([`custom_commands.cpp`](../../../../custom_firmware/patches/v01_19_02_to_v00_11_92/src/custom_commands.cpp)) | Intercepts unrecognized `X:` commands (`TICMode:0..4`) on `Serial1`. Unrecognized commands still fall back to printing `Default:<line>` and return cleanly through stock epilogue (`0x0BF46`). |
| **Hook #8**<br>State `'C'` `CC:` Trace | `0x1BCA8` – `0x1BCAF` | 8 B | `#81`<br>(8 diff B) | `call 0x251d6`<br>`jmp 0x1bd1a` | `custom_print_final_cc`<br>([`custom_commands.cpp`](../../../../custom_firmware/patches/v01_19_02_to_v00_11_92/src/custom_commands.cpp)) | Replaces only the inline `CC:xx` serial print block inside State `'C'` (`0x1BCA8`–`0x1BD19`, right when CP transitions to +6 V ready) so fractional setpoints are logged accurately before rejoining the untouched stock contactor-closing check at `0x1BD1A`. |
| **Version String**<br>`.data` Load Image | `0x237DC` – `0x237E1` | 6 B | `#82`–`#83`<br>(3 diff B) | ASCII `"001192"`<br>(was `"011902"`) | `g_fw_version_02e0` init<br>(SRAM `0x02E0`) | Identifies the patched firmware as `V00.11.92` in `SoftwareVersion?` / `Ver?` responses while keeping the 6-digit numeric format expected by stock parsers (`0x237DC` `'0'`, `0x237DE` `'1'`, and `0x237E1` `'2'` match stock bytes). |
| **Heap Start**<br>`.data` Load Image | `0x23829` – `0x2382A` | 2 B | `#84`<br>(2 diff B) | `0x1400` (`00 14` LE)<br>(was `0x1398`) | `__malloc_heap_start`<br>(SRAM `0x032D`) | Shifts `avr-libc` heap start to `0x1400`, isolating custom SRAM state (`0x1398`–`0x13FE`) strictly below `malloc()` and leaving `3,584` contiguous bytes for heap + stack. |
| **Appended Section**<br>`.custom_text` | `0x24092` – `0x25593` | 5,378 B | `#85`<br>(5,378 diff B) | Custom `.custom_code` + `libgcc` + `.progmem.custom` | See Section 2 below<br>([`custom_commands.cpp`](../../../../custom_firmware/patches/v01_19_02_to_v00_11_92/src/custom_commands.cpp)) | Appended strictly after stock `__data_load_end` (`0x24092`), well below the `0x3C000` application ceiling and `0x3E000` bootloader boundary. |

---

## 2. Symbol Map of Injected Code Regions

### 2.1 In-Place TIC Parser Slot (`0x09E10` – `0x0AD11`, from [`tic_patch.cpp`](../../../../custom_firmware/patches/v01_19_02_to_v00_11_92/src/tic_patch.cpp))

| Flash Address | Size (Bytes) | Symbol | Role |
| :--- | ---: | :--- | :--- |
| `0x09E10` | 3,068 | `parse_tic` | Main non-blocking Linky TIC group reader, Enedis checksum verifier, signal-loss watchdog caller, and Historic-mode (1200 bps) decoder |
| `0x0AA0C` | 34 | `str_equals` | RAM-to-PROGMEM exact label comparator |
| `0x0AA2E` | 50 | `str_contains` | RAM-to-PROGMEM substring matcher (`"HC"` / `"CREUS"`) |
| `0x0AA60` | 60 | `parse_u16` | Unsigned 16-bit ASCII integer parser |
| `0x0AA9C` | 144 | `sw_read_byte_9600` | Glitch-checked `Timer0` 9600 bps 7E1 byte sampler on `PJ0` with watchdog feed (`wdr`) |
| `0x0AB2C` | 130 | `tic_read_byte` | Unified byte reader dispatching between 1200 bps UART/SoftwareSerial and 9600 bps sampler |
| `0x0ABAE` | 48 | `.rodata` labels | Short PROGMEM TIC labels (`"ISOUSC"`, `"IINST"`, `"IINST1"`, `"IINST2"`, `"IINST3"`, `"PTEC"`, `"HC"`, `"CREUS"`) |
| `0x0ABDE` | 308 | *(zero padding)* | Deterministic `0x00` fill up to `0x0AD12` boundary |

### 2.2 Appended `.custom_text` Region (`0x24092` – `0x25593`, from [`custom_commands.cpp`](../../../../custom_firmware/patches/v01_19_02_to_v00_11_92/src/custom_commands.cpp))

| Flash Address | Size (Bytes) | Symbol | Role |
| :--- | ---: | :--- | :--- |
| `0x24092` | 46 | `get_final_cc_tenths` | Reads active fractional final setpoint (`0.1 A` units) with magic-word validation |
| `0x240C0` | 38 | `is_cmd_end` | Checks supervisor frame terminators (`\0`, `\r`, `\n`, `*`) |
| `0x240E6` | 96 | `cmd_is_exact` | Far-PROGMEM exact command matcher (uses `ELPM` via `pgm_read_byte_far`) |
| `0x24146` | 44 | `get_tic_mode` | Reads validated `TICMode` (`0..4`, defaults to `1 = TIC_MODE_BOTH`) |
| `0x24172` | 208 | `init_tic_domo_if_needed` | Initializes isolated-SRAM `TicDomo` telemetry structure (`0x13A8`, magic `0xD040`) |
| `0x24242` | 144 | `clear_tic_sram_cache` | Wipes cached TIC SRAM registers (`0x0203`–`0x0219` and `TicDomo`), `S_OVERLOAD_START`, and `S_TIC_DATA_VALID` |
| `0x242D2` | 82 | `apply_tic_mode_effects` | Applies load-shedding / `HC` neutral overrides according to `TICMode` (inlines `reset_tic_telemetry_data` on `TICMode:0`) |
| `0x24324` | 62 | `copy_short_str` | Bounded non-whitespace token copy into `TicDomo` |
| `0x24362` | 104 | `str_contains_far` | Far-PROGMEM substring matcher (`> 64 KB` Flash safe) |
| `0x243CA` | 58 | `str_eq_far` | Far-PROGMEM exact string comparator (`> 64 KB` Flash safe) |
| `0x24404` | 84 | `parse_u32_custom` | Unsigned 32-bit ASCII integer parser (Wh energy indexes) |
| `0x24458` | 314 | `tic_parse_hist_extra` | Historic TIC extended label decoder (`PAPP`, `BASE`, `HCHC`, `HCHP`, `ADPS`, `DEMAIN`, `PTEC`) |
| `0x24592` | 80 | `check_tic_signal_loss_timeout` | Purges cached TIC SRAM after `30,000 ms` without valid TIC group while preserving stock `G_TIC_FRAME_SEEN` (`0x0C3B`) |
| `0x245E2` | 166 | `update_overload_status_custom` | 30-second debounce timer before asserting the `>= 125%` overload shedding flag (`0x0BEF`) |
| `0x24688` | 10 | `s1_write` | Thin wrapper around stock `Serial1.write(c)` (`0x1C716`) |
| `0x24692` | 196 | `s1_print_u32` | Allocation-free `uint32_t` / `uint16_t` decimal printer on `Serial1` |
| `0x24756` | 80 | `print_cc_tenths` | Prints `CC` setpoint in `xx` or `xx.y` format |
| `0x247A6` | 52 | `s1_print_far` | Far-PROGMEM string printer (`ELPM`) on `Serial1` |
| `0x247DA` | 160 | `print_kv_str` / `kv32` / `kv16` | Key-value field formatters for `TICInfo:` output |
| `0x2487A` | 98 | `check_update_auth_5dig` | Validates 5-digit `UpdateAuth:` code and arms bootloader entry flags |
| `0x248DC` | 1,268 | `dispatch_custom_cmd` | Handles `TICInfo?` (inlined `print_tic_telemetry`), `About?`, `TICMode?`, `TICMode:0..4`, `SessionCount?`, `TotalEnergy?`, and preserves `Default:` fallback |
| `0x24DD0` | 524 | `custom_calc_setpoint_and_pwm` | Computes 0.1 A current setpoint across all safety limits and configures 1 kHz 16-bit `Timer3` PWM |
| `0x24FDC` | 16 | `custom_refresh_10s` | 10-second periodic TIC signal-loss timeout check, `TICMode` refresh, and CP PWM update |
| `0x24FEC` | 424 | `custom_handle_cc_set` | Parses integer/fractional `CC:` commands (LTO-inlined `mark_tic_valid_group_rx` / `tic_parse_std_group` / `parse_tenths_flexible`) |
| `0x25194` | 66 | `custom_handle_cc_query` | Responds to `CC?` with integer or fractional `0.1 A` precision |
| `0x251D6` | 32 | `custom_print_final_cc` | Emits `CC:xx[.y]` trace upon State `'C'` transition |
| `0x251F6` | 160 | `__udivmodhi4`, `__udivmodsi4`, `__umulhisi3`, `__muluhisi3` | Standard `avr-gcc` (`libgcc`) integer division and multiplication routines |
| `0x25296` | 766 | `.progmem.custom` | Far-PROGMEM read-only string literals (`CUSTOM_STR` table, `0x25296` – `0x25593`) |
