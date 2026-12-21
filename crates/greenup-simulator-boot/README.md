# `greenup-simulator-boot`

High-fidelity simulator of the **ATmega2560 bootloader** and of the **bootloader entry mechanism** of Legrand Green'up Premium charging stations, faithful to the complete reverse engineering documented in `greenup-heart/bootloader/`.

It lets you develop and test **end to end** on a Linux/WSL/macOS workstation or in CI:
- **`greenup-flash`** on **`UART1`** (internal USB maintenance port: `RaspberryPiModeOK` handshake, identity, `UpdateAuth:` CRC-16 Modbus 28 bytes / 5-digit custom, `0x1B` escape sequence, `WDTO_8S` Watchdog, `0x00` wake-up byte, and real dialogue with `avrdude -p m2560 -c wiring`).
- **Future Bluetooth OTA tools** on **`UART0`** (binary BLE protocol FC `0x04` register `35` triggering `asm("jmp 0x3C000")`, dual-UART arbitration, `0xC9` wait beacon, fast anti-lockup exit, proprietary streaming in `260`-byte packets, `256 × 0xFF` EOF detector, and emergency erase on mains loss `PC7 == 0`).

---

## Architecture

- **`memory.rs`** : ATmega2560 Flash memory (`256 KB`, NOR semantics `&=`), EEPROM (`4 KB`), fuses/lock bits/signature (`1E 98 01`), and strict protection of the `0x3C000` erase ceiling and of the `0x3E000..0x3FFFF` bootloader area.
- **`stk500v2.rs`** : Complete STK500v2 state machine (standard `UART1` + `UART0` 260-byte OTA streaming + exact quirks of `bootloader.c`, including status `0x01` on `CMD_LEAVE_PROGMODE_ISP` on `UART1` and the 32-bit wrap on `CMD_LOAD_ADDRESS`).
- **`app_uart.rs`** : Application layer `Serial1` (`UART1` ASCII) and `Serial` (`UART0` BLE FC `0x04`), 28-byte `UpdateAuth:` computation, and SHA-256 re-identification of the firmware at the `0x0000` application jump.
- **`lifecycle.rs`** : Full orchestrator (`ApplicationRunning` → `WatchdogCountdown` / `Uart0JmpCountdown` → `BootloaderActive` → `jump_to_0x0000`).
- **`faults.rs`** : Fault injection (`UpdateAuth` rejection, bootloader silence, Flash write corruption, OTA timeout, `0x1B` refusal).
- **`pty.rs` / `worker.rs`** : POSIX PTY transport (`openpty`) that **immediately closes the `slave` descriptor** on the simulator side so that `ensure_port_not_in_use()` (`/proc/<pid>/fd`) and the `SerialSession` → `avrdude` handover work exactly as with a physical USB-serial adapter.

---

## Interactive CLI usage

Run the simulator with real hardware timings (`WDT 8.2 s`, `5 s` bootloader window) or in accelerated mode (`--fast`):

```bash
# Terminal 1: start the simulator on /tmp/ttyUSB_sim_boot (and optionally --uart0 /tmp/ttyUSB_sim_ble)
cargo run -p greenup-simulator-boot -- --uart1 /tmp/ttyUSB_sim_boot --verbose

# Terminal 2: point greenup-flash at the virtual port
cargo run -- info --port /tmp/ttyUSB_sim_boot
cargo run -- backup --port /tmp/ttyUSB_sim_boot
cargo run -- debug-bootloader --port /tmp/ttyUSB_sim_boot
```

Interactive commands available in the simulator console:
- `status` : shows the current phase, the active firmware, the virtual LEDs (Red/White/Green) and the SHA-256 hashes.
- `state <A|B|C|E>` : changes the station's FSM state (e.g. `state B` to simulate a plugged-in vehicle).
- `mains <on|off>` : simulates the `PC7` mains signal (230 V cut during `UART0` OTA).
- `bootloader` : forces immediate entry into the bootloader window.
- `fault <auth|esc|silent|corrupt|ota-timeout|clear>` : injects or resets a fault.
