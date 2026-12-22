# Custom Firmware Features (`V00.11.92`)

This guide provides a high-level, user-friendly overview of the features and fixes introduced by the custom patch **`V01.19.02` → `V00.11.92`** (also available as a direct differential trampoline upgrade from **`V00.11.91` → `V00.11.92`**) for the **Legrand Green'up Premium** charging station.

> **What's new in `V00.11.92`:**
> - **Lifetime EEPROM Counters over UART (`SessionCount?` & `TotalEnergy?`):** On-demand `Serial1` queries exposing the station's persistent lifetime charging-session count and cumulative energy odometer (in Wh), allowing supervisors like `greenup-link` to resynchronize their counters at startup without entering bootloader mode.
> - **Automatic TIC signal-loss SRAM cache expiration (`30 s` grace window):** If the Linky TIC signal is lost for any reason (unplugged wire, meter interruption, baudrate mismatch, EMI noise, or runtime mode switch), all cached TIC registers in SRAM are automatically re-initialized after **30 seconds** without a valid Enedis checksum-certified group, and `TICInfo?` cleanly transitions back to `TICInfo:AUCUN`. This prevents reporting stale power, voltage, or tariff values to `greenup-link`, while absorbing brief momentary signal glitches (`< 30 s`) without premature disconnect alerts or side effects on the station's native front-panel red LED indicator.

> For low-level memory maps, untouched electrical safety guarantees, C++ source code, and independent `avr-objdump` verification steps, see [`AUDIT.md`](./AUDIT.md).

All commands listed below are exchanged over the station's local `Serial1` supervisor UART interface (`115200 8N1`), either via [`greenup-link`](https://github.com/BolzaW/greenup-link) or any serial terminal.

---

## 1. Firmware Identification (`About?`)

### What it does
Adds a simple identification query so users and external controllers (such as `greenup-link`, Home Assistant, or EVCC integrations) can immediately confirm that the station is running the custom firmware rather than stock Legrand firmware.

### Usage
```text
> About?
< About:Custom FW patch V00.11.92 (based on official V01.19.02) | Author: BolzaW | https://github.com/BolzaW/greenup-flash
```

*(Note: the standard `SoftwareVersion?` / `Ver?` query also reports `V00.11.92`.)*

---

## 2. Smart-Meter Linky TIC Telemetry (`TICInfo?`) & Signal-Loss Expiration

### What it does
If your station is wired to a French Enedis Linky smart meter's **TIC** terminals (`I1`/`I2`), the stock firmware only uses that signal internally for load shedding and off-peak gating—without exposing the underlying meter readings to the supervisor.

`V00.11.92` exposes the full decoded smart-meter telemetry on demand over `Serial1`, effectively turning your charging station into a wired Linky energy meter for home automation and solar-surplus management without adding unsolicited serial traffic.

### Automatic Signal-Loss Protection (`V00.11.92`)
- **Checksum-certified freshness tracking:** Only valid Enedis checksum-verified TIC groups refresh the freshness timestamp (ignoring random electrical noise on floating `I1`/`I2` wires).
- **30-second grace period:** Momentary TIC hiccups, meter pauses, or internal BLE resets shorter than `30 seconds` retain the cached telemetry so `greenup-link`, EVCC, and Home Assistant are not spammed with false disconnect alerts.
- **Clean SRAM reset after `30 s`:** Once `30 seconds` elapse without any valid TIC group, all TIC registers in SRAM (`URMS*`, `IRMS*`, `SINST*`, `PREF`, `IINST*`, `ISOUSC`, `EAST`, `EAIT`, `LTARF`, `PTEC`, etc.) are wiped back to their unreceived sentinel values and `TICInfo?` replies `TICInfo:AUCUN`. When the TIC signal returns, only freshly received meter registers are reported—never stale pre-outage values.

### Usage
- **On-demand query:** send `TICInfo?`

### Response Formats
Only fields actually received from the meter are included in the semicolon-separated key-value line:

- **No TIC signal / TIC lost for `>= 30 s` / TIC disabled (`TICMode:0`):**
  ```text
  > TICInfo?
  < TICInfo:AUCUN
  ```
- **Enedis Standard Mode (`9600 bps`):**
  ```text
  > TICInfo?
  < TICInfo:STANDARD;URMS1:234;IRMS1:12;PREF:9;SINSTS:2810;SINSTI:0;EAST:14582310;EAIT:421050;EASF01:9120400;EASF02:5461910;NTARF:2;STGE:003A4401;LTARF:HEURE CREUSE
  ```
  *Supported fields:* per-phase voltages (`URMS1..3`), per-phase RMS currents (`IRMS1..3`), subscribed power (`PREF`), instantaneous import apparent power (`SINSTS` in single-phase or `SINSTS1..3` in three-phase), instantaneous solar export power (`SINSTI`), total import/export energy indexes in Wh (`EAST`, `EAIT`, `EASF01`, `EASF02`), active tariff index (`NTARF`), status register (`STGE`), and tariff label (`LTARF`).

- **Enedis Historic Mode (`1200 bps`):**
  ```text
  > TICInfo?
  < TICInfo:HISTORIQUE;IINST:12;ISOUSC:45;PAPP:2760;HCHC:9120400;HCHP:5461910;PTEC:HC..
  ```
  *Supported fields:* per-phase currents (`IINST`, `IINST2`, `IINST3`), subscribed current (`ISOUSC`), apparent power (`PAPP`), energy indexes (`BASE`, `HCHC`, `HCHP`), overload warning (`ADPS`), Tempo next-day color (`DEMAIN`), and tariff period (`PTEC`).

---

## 3. Configurable TIC Operating Modes (`TICMode?` & `TICMode:X`)

### What it does
On stock firmware, enabling the Linky TIC input couples two behaviors together: **dynamic load shedding** (*délestage*) and **off-peak/peak tariff gating** (*Heures Creuses / Heures Pleines*). For example, you could not easily read Linky telemetry or keep overload protection active while charging from solar surplus during peak hours.

The custom firmware provides 5 selectable operating modes so you can choose exactly how the station reacts to the TIC signal:

| Mode | Name | Dynamic Load Shedding | Off-Peak (`HC/HP`) Gating | `TICInfo?` Telemetry | Typical Use Case |
| :---: | :--- | :---: | :---: | :---: | :--- |
| **`0`** | **Disabled** | Off | Off | Off (`AUCUN`) | Completely ignore the wired TIC input. |
| **`1`** | **Both** *(default)* | **On** | **On** | **On** | Stock-equivalent behavior with full telemetry added. |
| **`2`** | **Load Shedding Only** | **On** | Off *(always allowed)* | **On** | Keep automatic breaker/house overload protection, while allowing charging anytime (e.g., daytime solar surplus). |
| **`3`** | **HC/HP Only** | Off | **On** | **On** | Restrict charging to off-peak hours without dynamic current throttling. |
| **`4`** | **Telemetry Only** | Off | Off | **On** | Pure Linky sensor mode: an external EMS (EVCC, Home Assistant, `greenup-link`) handles all charging decisions. |

### Usage
```text
# Query current mode (defaults to 1 at boot)
> TICMode?
< TICMode:1

# Switch to Telemetry-Only mode
> TICMode:4
< TICMode:4

# Invalid argument
> TICMode:9
< TICMode:NOK
```

*(Note: `TICMode` is stored in isolated SRAM and resets to the safe default `1` on power cycle, so a supervisor like `greenup-link` can apply your preferred mode at startup.)*

---

## 4. High-Resolution 0.1 A Current Setpoint & Lower `6.0 A` Minimum (`CC:xx.y` & `CC?`)

### What it does
The stock Legrand firmware only accepts integer-ampere setpoints (`8 A`, `9 A`, `10 A`, ...), which corresponds to coarse ~230 W steps in single-phase (or ~690 W steps in three-phase). Furthermore, it enforces a conservative minimum charging floor of **`7–8 A` in single-phase** and **`13 A` in three-phase** (~9 kW!).

The custom firmware improves both granularity and minimum power:
- **`0.1 A` resolution:** Upgrades the Control Pilot (`IEC 61851-1`) PWM generator (`Timer3` on `OC3A`) to **16-bit Fast PWM at an exact `1,000.0 Hz`**, enabling **`0.1 A` current-setpoint resolution** (~23 W steps in single-phase / ~69 W in three-phase) for much tighter solar-surplus tracking and dynamic load balancing.
- **Lower `6.0 A` minimum floor (single- & three-phase):** Lowers the minimum charging current floor to the **IEC 61851-1 normative minimum of `6.0 A`** (`10.0%` duty cycle) in **both single-phase and three-phase** (down from `7–8 A` in single-phase and `13 A` in three-phase). This unlocks low-power charging down to ~1.38 kW in single-phase and ~4.1 kW in three-phase.

### Usage
- **Set current (`CC:`):** accepts both legacy integers and `0.1 A` decimals (`.` or `,` separator) from `0.0` to `63.0 A`:
  ```text
  > CC:14.5
  < CC:14.5

  > CC:08,2
  < CC:08.2

  > CC:16
  < CC:16

  > CC:99
  < CC:NOK
  ```
  If a charging session is active (`State` in `C`, `D`, `E`, `I`), the Control Pilot PWM duty cycle updates immediately.
- **Query current (`CC?`):** returns `CC:xx` for whole integers (100% backward-compatible with legacy parsers) or `CC:xx.y` when a fractional setpoint is active:
  ```text
  > CC?
  < CC:14.5
  ```

### Built-in Safety Limits
Fractional setpoints **never** bypass hardware or normative safety limits. The effective charging current is always computed as the minimum of:
- Station hardware rating (`CCS`),
- Attached charging cable ampacity (Proximity Pilot resistor),
- Direct `16 A` cap if active,
- Active Linky TIC load-shedding limit (when enabled),
- DIP switch / Modbus / calendar / supervisor `CC:` limit,

and the Control Pilot PWM output is strictly clamped to the **IEC 61851-1 normative minimum floor of `6.0 A` (`10.0%` duty cycle)** in both single-phase and three-phase.

---

## 5. Enedis Linky TIC Standard (`9600 bps`) Fix & SRAM Heap Isolation

### What was improved
- **Reliable 9600 bps reception:** Uses a glitch-filtered `Timer0` 7E1 bit sampler (verifying the start-bit midpoint and even parity) while keeping hardware watchdog feeding active.
- **Strict Enedis frame validation:** Properly handles both Standard (`\t`-delimited with optional intermediate timestamp fields) and Historic (` `-delimited) group formats and validates every Enedis checksum before accepting a measurement.
- **Non-blocking execution:** Bounds parsing time (`<= 25 ms`, max 4 dataset groups per main-loop pass) so the main EVSE control loop is never starved.
- **30-second overload debounce:** Requires a sustained `>= 125%` house-current overload for **30 continuous seconds** before asserting the overload load-shedding flag, preventing nuisance trips caused by short appliance startup spikes.
- **Single-phase & three-phase support:** Computes available current accurately across `PREF`/`PCOUP`, `URMS1..3` (bounded to `180..260 V` with `230 V` fallback), `IRMS1..3`, and `SINSTS1..3`.
- **Hardware-level SRAM heap isolation:** Dedicates `0x1398`–`0x13FF` (`104` bytes) after stock `.bss` to custom state and shifts `avr-libc`'s `__malloc_heap_start` to `0x1400`, guaranteeing zero heap/custom-state collision across multi-month uptimes.

---

## 6. Lifetime EEPROM Counters (`SessionCount?` & `TotalEnergy?`)

### What it does
Internally, the stock Legrand firmware persists two lifetime counters in the ATmega2560 EEPROM (`SessionCount` at `0x0105` and `TotalEnergy` in Wh at `0x0337`), neither of which is reset by a factory reset. On stock firmware, those counters are only accessible via Modbus RTU (RS485, unavailable when Linky TIC is active) or by dumping EEPROM in bootloader mode.

`V00.11.92` exposes both counters on demand over the local `Serial1` UART interface as fast, read-only SRAM queries (zero EEPROM writes, zero unsolicited traffic), making it effortless for external supervisors (`greenup-link`, Home Assistant, EVCC) to resynchronize their lifetime counters on startup.

### Usage
```text
# Total number of charging sessions started over the station's lifetime
> SessionCount?
< SessionCount:810

# Cumulative lifetime energy delivered across completed sessions (in Wh)
> TotalEnergy?
< TotalEnergy:11746031
```

### Details & Notes
- **Units:** `TotalEnergy?` returns an unsigned 32-bit integer in **Wh** (consistent with `EAST` / `BASE` / `HCHC` / `HCHP` in `TICInfo?` and Modbus register `0x5070`–`0x5071`).
- **Update timing:** `SessionCount` increments when a charging session starts; `TotalEnergy` is consolidated by the stock firmware at the end of each completed charging session (read-only SRAM mirrors of EEPROM addresses `0x0105` and `0x0337`).
- **Virgin-EEPROM safeguard:** On brand-new boards where EEPROM `0x0337` is still blank (`0xFFFFFFFF`), stock `setup()` leaves `0xFFFFFFFF` in SRAM `0x0C61`; `TotalEnergy?` (and `SessionCount?`) safely normalize `0xFFFFFFFF` to `0`.

---

## Additional Maintenance Improvement

- **Simplified Local `UpdateAuth:`:** On the local wired `Serial1` interface, `V00.11.92` accepts any 5-digit numeric code (`UpdateAuth:00000`–`UpdateAuth:99999`) to arm the bootloader for future updates or stock restoration via `greenup-flash` (while keeping the stock `State:A` idle safety check in `greenup-flash`).
- **Native Rollback Safety:** Because the custom version string (`V00.11.92`) is lower than official Legrand releases (`V01.xx.xx`), you can always restore an official firmware either via `greenup-flash flash <your_backup.hex>` or via the official Legrand mobile app.
