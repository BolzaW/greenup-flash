# `greenup-simulator-boot`

Simulateur haute fidélité du **bootloader ATmega2560** et de la **mécanique d'entrée en bootloader** des bornes Legrand Green'up Premium, fidèle à la rétro-ingénierie complète documentée dans `greenup-heart/bootloader/`.

Il permet de développer et tester **de bout en bout** sur un poste Linux/WSL/macOS ou en CI :
- **`greenup-flash`** sur **`UART1`** (port USB maintenance interne : handshake `RaspberryPiModeOK`, identité, `UpdateAuth:` CRC-16 Modbus 28 octets / 5 chiffres custom, séquence d'échappement `0x1B`, Watchdog `WDTO_8S`, octet de réveil `0x00`, et dialogue réel avec `avrdude -p m2560 -c wiring`).
- **Les futurs outils OTA Bluetooth** sur **`UART0`** (protocole BLE binaire FC `0x04` registre `35` déclenchant `asm("jmp 0x3C000")`, arbitrage double UART, balise d'attente `0xC9`, sortie rapide anti-blocage, streaming propriétaire par paquets de `260` octets, détecteur EOF `256 × 0xFF`, et effacement d'urgence sur coupure secteur `PC7 == 0`).

---

## Architecture

- **`memory.rs`** : Mémoire Flash ATmega2560 (`256 Ko`, sémantique NOR `&=`), EEPROM (`4 Ko`), fusibles/lock bits/signature (`1E 98 01`), et protection stricte du plafond d'effacement `0x3C000` et de la zone bootloader `0x3E000..0x3FFFF`.
- **`stk500v2.rs`** : Automate STK500v2 complet (`UART1` standard + `UART0` OTA streaming 260 octets + quirks exacts de `bootloader.c`, dont le statut `0x01` sur `CMD_LEAVE_PROGMODE_ISP` en `UART1` et le wrap 32 bits sur `CMD_LOAD_ADDRESS`).
- **`app_uart.rs`** : Couche applicative `Serial1` (`UART1` ASCII) et `Serial` (`UART0` BLE FC `0x04`), calcul `UpdateAuth:` sur 28 octets, et ré-identification SHA-256 du firmware au saut applicatif `0x0000`.
- **`lifecycle.rs`** : Orchestrateur complet (`ApplicationRunning` → `WatchdogCountdown` / `Uart0JmpCountdown` → `BootloaderActive` → `jump_to_0x0000`).
- **`faults.rs`** : Injection de pannes (rejet `UpdateAuth`, silence bootloader, corruption d'écriture Flash, timeout OTA, refus `0x1B`).
- **`pty.rs` / `worker.rs`** : Transport POSIX PTY (`openpty`) qui **ferme immédiatement le descripteur `slave`** côté simulateur afin que `ensure_port_not_in_use()` (`/proc/<pid>/fd`) et la bascule `SerialSession` → `avrdude` fonctionnent exactement comme sur un adaptateur USB-série physique.

---

## Utilisation en CLI interactive

Lancer le simulateur avec les temporisations matérielles réelles (`WDT 8,2 s`, fenêtre bootloader `5 s`) ou en mode accéléré (`--fast`) :

```bash
# Terminal 1 : démarrer le simulateur sur /tmp/ttyUSB_sim_boot (et optionnellement --uart0 /tmp/ttyUSB_sim_ble)
cargo run -p greenup-simulator-boot -- --uart1 /tmp/ttyUSB_sim_boot --verbose

# Terminal 2 : pointer greenup-flash vers le port virtuel
cargo run -- info --port /tmp/ttyUSB_sim_boot
cargo run -- backup --port /tmp/ttyUSB_sim_boot
cargo run -- debug-bootloader --port /tmp/ttyUSB_sim_boot
```

Commandes interactives disponibles dans la console du simulateur :
- `status` : affiche la phase courante, le firmware actif, les LEDs virtuelles (Rouge/Blanc/Vert) et les SHA-256.
- `state <A|B|C|E>` : modifie l'état FSM de la borne (ex. `state B` pour simuler un véhicule branché).
- `mains <on|off>` : simule le signal secteur `PC7` (coupure 230 V pendant OTA `UART0`).
- `bootloader` : force l'entrée immédiate dans la fenêtre bootloader.
- `fault <auth|esc|silent|corrupt|ota-timeout|clear>` : injecte ou réinitialise une panne.
