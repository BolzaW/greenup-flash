use std::time::Duration;

use crate::app_uart::{
    AppUartState, BoardIdentity, FirmwareProfile, KnownFirmwareEntry, builtin_firmware_catalog,
    identify_firmware_in_flash,
};
use crate::faults::FaultConfig;
use crate::memory::SimMemory;
use crate::stk500v2::{BootLeds, BootPort, BootTiming, BootloaderEngine};

/// Timing profile of the simulator (faithful to real hardware or accelerated for tests).
#[derive(Debug, Clone, Copy)]
pub struct LifecycleTiming {
    /// Duration of the `WDTO_8S` Watchdog after `0x1B` on `UART1` (~8.2 s real on an ATmega2560 at 5 V).
    pub wdt_reboot_delay: Duration,
    /// LED blink delay before `asm("jmp 0x3C000")` on `UART0` (~1.5 s real).
    pub uart0_jmp_delay: Duration,
    /// Internal bootloader delays (`boot_window`, `0xC9` beacon, OTA timeout).
    pub boot: BootTiming,
}

impl LifecycleTiming {
    pub fn realistic() -> Self {
        Self {
            wdt_reboot_delay: Duration::from_millis(8200),
            uart0_jmp_delay: Duration::from_millis(1500),
            boot: BootTiming::realistic(),
        }
    }

    pub fn fast_for_tests() -> Self {
        Self {
            wdt_reboot_delay: Duration::from_millis(60),
            uart0_jmp_delay: Duration::from_millis(10),
            boot: BootTiming::fast_for_tests(),
        }
    }
}

/// Current phase of the simulated ATmega2560.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BoardPhaseKind {
    ApplicationRunning,
    WatchdogCountdown,
    Uart0JmpCountdown,
    BootloaderActive,
}

#[derive(Debug, Clone)]
enum LifecycleState {
    Application(AppUartState),
    WatchdogCountdown { elapsed: Duration, target: Duration },
    Uart0JmpCountdown { elapsed: Duration, target: Duration },
    Bootloader(BootloaderEngine),
}

/// Result of a simulation step (`feed_bytes` or `tick`).
#[derive(Debug, Clone, Default)]
pub struct SimStepOutcome {
    pub uart0_tx: Vec<u8>,
    pub uart1_tx: Vec<u8>,
    pub leds: BootLeds,
    pub phase_changed_to: Option<BoardPhaseKind>,
}

/// Startup configuration of a simulated board.
#[derive(Debug, Clone)]
pub struct SimBoardConfig {
    pub identity: BoardIdentity,
    pub initial_firmware: FirmwareProfile,
    pub timing: LifecycleTiming,
    pub mains_present: bool,
    pub start_in_bootloader: bool,
}

impl Default for SimBoardConfig {
    fn default() -> Self {
        Self {
            identity: BoardIdentity::default(),
            initial_firmware: FirmwareProfile {
                software_version: "V01.19.02".into(),
                about: None,
                is_custom: false,
            },
            timing: LifecycleTiming::fast_for_tests(),
            mains_present: true,
            start_in_bootloader: false,
        }
    }
}

/// Complete in-memory simulator of the ATmega2560 board (Application + Watchdog + UART0/UART1 Bootloader + Flash).
#[derive(Debug, Clone)]
pub struct SimBoard {
    pub memory: SimMemory,
    pub identity: BoardIdentity,
    pub fallback_firmware: FirmwareProfile,
    pub catalog: Vec<KnownFirmwareEntry>,
    pub faults: FaultConfig,
    pub timing: LifecycleTiming,
    pub mains_present: bool,
    lifecycle: LifecycleState,
}

impl SimBoard {
    pub fn new(config: SimBoardConfig) -> Self {
        let catalog = builtin_firmware_catalog();
        let lifecycle = if config.start_in_bootloader {
            LifecycleState::Bootloader(BootloaderEngine::new(
                config.mains_present,
                config.timing.boot,
            ))
        } else {
            LifecycleState::Application(AppUartState::new(
                config.identity.clone(),
                config.initial_firmware.clone(),
            ))
        };

        let mut memory = SimMemory::new();
        memory.write_eeprom_identity(
            &config.identity.reference,
            &config.identity.serial_number,
            &config.initial_firmware.software_version,
            &config.identity.hardware_version,
            &config.identity.week_year_production,
        );

        Self {
            memory,
            identity: config.identity,
            fallback_firmware: config.initial_firmware,
            catalog,
            faults: FaultConfig::default(),
            timing: config.timing,
            mains_present: config.mains_present,
            lifecycle,
        }
    }

    /// Registers a synthetic (or local) firmware in the post-flash recognition catalog.
    pub fn register_firmware(&mut self, bytes: &[u8], profile: FirmwareProfile) {
        self.catalog.push(KnownFirmwareEntry {
            size: bytes.len(),
            sha256: crate::memory::sha256_hex(bytes),
            profile,
        });
    }

    /// Loads application bytes into Flash and updates the current profile if in Application mode.
    pub fn load_app_image(&mut self, bytes: &[u8], profile: FirmwareProfile) -> Result<(), String> {
        self.memory.load_app_bytes(bytes)?;
        self.register_firmware(bytes, profile.clone());
        self.fallback_firmware = profile.clone();
        self.memory
            .write_eeprom_software_version(&profile.software_version);
        if let LifecycleState::Application(ref mut app) = self.lifecycle {
            app.firmware = profile;
        }
        Ok(())
    }

    pub fn phase_kind(&self) -> BoardPhaseKind {
        match self.lifecycle {
            LifecycleState::Application(_) => BoardPhaseKind::ApplicationRunning,
            LifecycleState::WatchdogCountdown { .. } => BoardPhaseKind::WatchdogCountdown,
            LifecycleState::Uart0JmpCountdown { .. } => BoardPhaseKind::Uart0JmpCountdown,
            LifecycleState::Bootloader(_) => BoardPhaseKind::BootloaderActive,
        }
    }

    pub fn current_firmware(&self) -> FirmwareProfile {
        match &self.lifecycle {
            LifecycleState::Application(app) => app.firmware.clone(),
            _ => identify_firmware_in_flash(&self.memory, &self.catalog, &self.fallback_firmware),
        }
    }

    pub fn current_leds(&self) -> BootLeds {
        match &self.lifecycle {
            LifecycleState::Application(_) => BootLeds {
                red: false,
                white: false,
                green: false,
            },
            LifecycleState::WatchdogCountdown { .. } => BootLeds {
                red: false,
                white: true,
                green: false,
            },
            LifecycleState::Uart0JmpCountdown { elapsed, target } => {
                // Faithful to `main_processing.cpp:607-611`: 6 x 250 ms alternating off/on
                let slice =
                    (elapsed.as_nanos().saturating_mul(6) / target.as_nanos().max(1)).min(5);
                let on = (slice & 1) == 1;
                BootLeds {
                    red: on,
                    white: on,
                    green: on,
                }
            }
            LifecycleState::Bootloader(boot) => boot.leds(),
        }
    }

    pub fn set_app_state(&mut self, new_state: char) {
        self.identity.initial_state = new_state;
        if let LifecycleState::Application(ref mut app) = self.lifecycle {
            app.state = new_state;
        }
    }

    pub fn set_identity(&mut self, f: impl FnOnce(&mut BoardIdentity)) {
        f(&mut self.identity);
        let sw_ver = match &self.lifecycle {
            LifecycleState::Application(app) => app.firmware.software_version.clone(),
            _ => self.fallback_firmware.software_version.clone(),
        };
        self.memory.write_eeprom_identity(
            &self.identity.reference,
            &self.identity.serial_number,
            &sw_ver,
            &self.identity.hardware_version,
            &self.identity.week_year_production,
        );
        if let LifecycleState::Application(ref mut app) = self.lifecycle {
            app.identity = self.identity.clone();
        }
    }

    pub fn set_mains_present(&mut self, present: bool) -> SimStepOutcome {
        self.mains_present = present;
        let mut out = SimStepOutcome {
            leds: self.current_leds(),
            ..Default::default()
        };

        let mut jumped = false;
        if let LifecycleState::Bootloader(ref mut boot) = self.lifecycle {
            let b_out = boot.set_mains_present(present, &mut self.memory);
            for p in b_out.tx {
                match p.port {
                    BootPort::Uart0 => out.uart0_tx.extend(p.bytes),
                    BootPort::Uart1 => out.uart1_tx.extend(p.bytes),
                }
            }
            out.leds = b_out.leds;
            jumped = b_out.exited_to_app;
        }

        if jumped {
            out.phase_changed_to = Some(self.jump_to_0x0000());
            out.leds = self.current_leds();
        }
        out
    }

    /// Forces immediate entry into the bootloader (equivalent to a hardware reset or a `0x3C000` jump).
    pub fn force_enter_bootloader(&mut self) {
        self.lifecycle =
            LifecycleState::Bootloader(BootloaderEngine::new(self.mains_present, self.timing.boot));
    }

    pub fn feed_bytes(&mut self, port: BootPort, bytes: &[u8]) -> SimStepOutcome {
        let mut out = SimStepOutcome {
            leds: self.current_leds(),
            ..Default::default()
        };

        match &mut self.lifecycle {
            LifecycleState::Application(app) => {
                let app_out = app.feed_bytes(port, bytes, &self.faults);
                out.uart0_tx = app_out.uart0_tx;
                out.uart1_tx = app_out.uart1_tx;
                if app_out.trigger_wdt_reboot {
                    let target = self
                        .faults
                        .wdt_duration_override
                        .unwrap_or(self.timing.wdt_reboot_delay);
                    self.lifecycle = LifecycleState::WatchdogCountdown {
                        elapsed: Duration::ZERO,
                        target,
                    };
                    out.phase_changed_to = Some(BoardPhaseKind::WatchdogCountdown);
                } else if app_out.trigger_direct_bootloader_jmp {
                    if self.timing.uart0_jmp_delay.is_zero() {
                        out.phase_changed_to = Some(self.execute_uart0_jmp_0x3c000());
                    } else {
                        self.lifecycle = LifecycleState::Uart0JmpCountdown {
                            elapsed: Duration::ZERO,
                            target: self.timing.uart0_jmp_delay,
                        };
                        out.phase_changed_to = Some(BoardPhaseKind::Uart0JmpCountdown);
                    }
                }
            }
            LifecycleState::WatchdogCountdown { .. } | LifecycleState::Uart0JmpCountdown { .. } => {
                // Radio silence during the reboot countdown
            }
            LifecycleState::Bootloader(boot) => {
                let b_out = boot.feed_bytes(port, bytes, &mut self.memory, &self.faults);
                for p in b_out.tx {
                    match p.port {
                        BootPort::Uart0 => out.uart0_tx.extend(p.bytes),
                        BootPort::Uart1 => out.uart1_tx.extend(p.bytes),
                    }
                }
                if b_out.exited_to_app {
                    out.phase_changed_to = Some(self.jump_to_0x0000());
                }
            }
        }

        out.leds = self.current_leds();
        out
    }

    pub fn tick(&mut self, dt: Duration) -> SimStepOutcome {
        let mut out = SimStepOutcome {
            leds: self.current_leds(),
            ..Default::default()
        };

        enum NextTransition {
            None,
            EnterBootloader,
            Uart0Jmp,
            JumpToApp,
        }

        let mut transition = NextTransition::None;

        match &mut self.lifecycle {
            LifecycleState::Application(app) => {
                let app_out = app.tick(dt, &self.faults);
                out.uart0_tx = app_out.uart0_tx;
                out.uart1_tx = app_out.uart1_tx;
            }
            LifecycleState::WatchdogCountdown { elapsed, target } => {
                *elapsed += dt;
                if *elapsed >= *target {
                    transition = NextTransition::EnterBootloader;
                }
            }
            LifecycleState::Uart0JmpCountdown { elapsed, target } => {
                *elapsed += dt;
                if *elapsed >= *target {
                    transition = NextTransition::Uart0Jmp;
                }
            }
            LifecycleState::Bootloader(boot) => {
                let b_out = boot.tick(dt, &mut self.memory, &self.faults);
                for p in b_out.tx {
                    match p.port {
                        BootPort::Uart0 => out.uart0_tx.extend(p.bytes),
                        BootPort::Uart1 => out.uart1_tx.extend(p.bytes),
                    }
                }
                if b_out.exited_to_app {
                    transition = NextTransition::JumpToApp;
                }
            }
        }

        match transition {
            NextTransition::None => {}
            NextTransition::EnterBootloader => {
                self.lifecycle = LifecycleState::Bootloader(BootloaderEngine::new(
                    self.mains_present,
                    self.timing.boot,
                ));
                out.phase_changed_to = Some(BoardPhaseKind::BootloaderActive);
            }
            NextTransition::Uart0Jmp => {
                out.phase_changed_to = Some(self.execute_uart0_jmp_0x3c000());
            }
            NextTransition::JumpToApp => {
                out.phase_changed_to = Some(self.jump_to_0x0000());
            }
        }

        out.leds = self.current_leds();
        out
    }

    /// Simulates `asm("jmp 0x3C000")` triggered by BLE FC 04 register 35:
    /// enters the bootloader at `0x3E000` only if the `0x3C000..0x3DFFF` gap is blank (`0xFF`).
    fn execute_uart0_jmp_0x3c000(&mut self) -> BoardPhaseKind {
        if self.memory.has_clean_jmp_slide() {
            self.lifecycle = LifecycleState::Bootloader(BootloaderEngine::new(
                self.mains_present,
                self.timing.boot,
            ));
            BoardPhaseKind::BootloaderActive
        } else {
            // Corrupted NOP-slide prevents clean entry into 0x3E000; model recovery back to app.
            self.jump_to_0x0000()
        }
    }

    /// Simulates the `ijmp 0x0000` instruction at the end of the bootloader:
    /// if the application Flash is blank (`0xFFFF`), slides back into the `0x3E000` bootloader;
    /// otherwise identifies the firmware present in Flash and restarts in `ApplicationRunning`.
    fn jump_to_0x0000(&mut self) -> BoardPhaseKind {
        if !self.memory.has_valid_reset_vector() {
            self.lifecycle = LifecycleState::Bootloader(BootloaderEngine::new(
                self.mains_present,
                self.timing.boot,
            ));
            return BoardPhaseKind::BootloaderActive;
        }

        let detected =
            identify_firmware_in_flash(&self.memory, &self.catalog, &self.fallback_firmware);
        self.fallback_firmware = detected.clone();
        // Faithful to `board_setup.cpp:352-385`: firmware writes its own SoftwareVersion
        // into EEPROM and reloads Reference/SerialNumber/HardwareVersion/WeekYearProduction.
        self.memory
            .write_eeprom_software_version(&detected.software_version);
        let (reference, serial_number, hardware_version, week_year_production) =
            self.memory.read_eeprom_identity_sanitized();
        self.identity.reference = reference;
        self.identity.serial_number = serial_number;
        self.identity.hardware_version = hardware_version;
        self.identity.week_year_production = week_year_production;

        self.lifecycle =
            LifecycleState::Application(AppUartState::new(self.identity.clone(), detected));
        BoardPhaseKind::ApplicationRunning
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app_uart::compute_update_auth_28;
    use crate::memory::SimMemory;
    use crate::stk500v2::{
        CMD_LEAVE_PROGMODE_ISP, CMD_LOAD_ADDRESS, CMD_PROGRAM_FLASH_ISP, CMD_SIGN_ON,
        build_stk500v2_frame,
    };

    #[test]
    fn full_in_memory_lifecycle_app_to_wdt_to_flash_to_reboot_new_version() {
        let mut board = SimBoard::new(SimBoardConfig::default());
        let fw_old = SimMemory::build_synthetic_app_image(82_000, "V01.19.02", 0xAA);
        let fw_new = SimMemory::build_synthetic_app_image(82_500, "V00.11.91", 0xBB);

        board
            .load_app_image(
                &fw_old,
                FirmwareProfile {
                    software_version: "V01.19.02".into(),
                    about: None,
                    is_custom: false,
                },
            )
            .unwrap();
        board.register_firmware(
            &fw_new,
            FirmwareProfile {
                software_version: "V00.11.91".into(),
                about: Some("Custom FW V00.11.91".into()),
                is_custom: true,
            },
        );

        // 1. Handshake + Auth + 0x1B
        let _ = board.feed_bytes(BootPort::Uart1, b"RaspberryPiModeOK\r");
        let auth = compute_update_auth_28(&board.identity, "V01.19.02");
        let o = board.feed_bytes(BootPort::Uart1, format!("UpdateAuth:{auth}\r").as_bytes());
        assert!(String::from_utf8_lossy(&o.uart1_tx).contains("UpdateCodeOK"));

        let o = board.feed_bytes(BootPort::Uart1, &[0x1B]);
        assert_eq!(o.phase_changed_to, Some(BoardPhaseKind::WatchdogCountdown));

        // Silence during WDT
        let o = board.feed_bytes(BootPort::Uart1, b"ping\r");
        assert!(o.uart1_tx.is_empty());

        // WDT expiry -> BootloaderActive
        let o = board.tick(Duration::from_millis(70));
        assert_eq!(o.phase_changed_to, Some(BoardPhaseKind::BootloaderActive));
        assert!(o.leds.red);

        // 2. Wake-up 0x00 + SIGN_ON + writing fw_new page by page + LEAVE_PROGMODE
        let _ = board.feed_bytes(BootPort::Uart1, &[0x00]);
        let o = board.feed_bytes(BootPort::Uart1, &build_stk500v2_frame(1, &[CMD_SIGN_ON]));
        assert!(!o.uart1_tx.is_empty());

        let _ = board.feed_bytes(
            BootPort::Uart1,
            &build_stk500v2_frame(2, &[CMD_LOAD_ADDRESS, 0, 0, 0, 0]),
        );

        let mut seq = 3u8;
        for chunk in fw_new.chunks(256) {
            let mut page = chunk.to_vec();
            page.resize(256, 0xFF);
            let mut body = vec![CMD_PROGRAM_FLASH_ISP, 0x01, 0x00, 0, 0, 0, 0, 0, 0, 0];
            body.extend_from_slice(&page);
            let o = board.feed_bytes(BootPort::Uart1, &build_stk500v2_frame(seq, &body));
            assert!(!o.uart1_tx.is_empty());
            seq = seq.wrapping_add(1).max(1);
        }

        let o = board.feed_bytes(
            BootPort::Uart1,
            &build_stk500v2_frame(seq, &[CMD_LEAVE_PROGMODE_ISP, 0x01, 0x01]),
        );
        assert_eq!(o.phase_changed_to, Some(BoardPhaseKind::ApplicationRunning));

        // 3. New firmware active: SoftwareVersion? and About? reflect fw_new
        let _ = board.feed_bytes(BootPort::Uart1, b"RaspberryPiModeOK\r");
        let o = board.feed_bytes(BootPort::Uart1, b"SoftwareVersion?\rAbout?\r");
        let resp = String::from_utf8_lossy(&o.uart1_tx);
        assert!(resp.contains("SoftwareVersion:V00.11.91"));
        assert!(resp.contains("About:Custom FW V00.11.91"));
    }

    #[test]
    fn boot_window_timeout_returns_to_app_and_erased_flash_reenters_bootloader() {
        let mut board = SimBoard::new(SimBoardConfig {
            start_in_bootloader: true,
            ..Default::default()
        });
        let fw = SimMemory::build_synthetic_app_image(82_000, "V01.19.02", 0xAA);
        board.memory.load_app_bytes(&fw).unwrap();

        // No traffic during the boot window -> jump to Application
        let o = board.tick(Duration::from_millis(300));
        assert_eq!(o.phase_changed_to, Some(BoardPhaseKind::ApplicationRunning));

        // If Flash is blank (reset vector 0xFFFF), the jump to 0x0000 slides back into the bootloader
        board.force_enter_bootloader();
        board.memory.erase_application_flash();
        let o = board.tick(Duration::from_millis(300));
        assert_eq!(o.phase_changed_to, Some(BoardPhaseKind::BootloaderActive));
    }

    #[test]
    fn jump_to_0x0000_syncs_identity_from_eeprom_and_updates_sw_version_in_eeprom() {
        let mut board = SimBoard::new(SimBoardConfig::default());
        let fw_new = SimMemory::build_synthetic_app_image(82_000, "V00.11.92", 0xCC);
        board.memory.load_app_bytes(&fw_new).unwrap();
        board.register_firmware(
            &fw_new,
            FirmwareProfile {
                software_version: "V00.11.92".into(),
                about: Some("Custom FW V00.11.92".into()),
                is_custom: true,
            },
        );

        // Modify EEPROM identity as if written by restore-eeprom --allow-mismatch
        board
            .memory
            .write_eeprom_identity("058001", "654321", "010320", "020102", "3524");

        board.force_enter_bootloader();
        let o = board.tick(Duration::from_millis(300));
        assert_eq!(o.phase_changed_to, Some(BoardPhaseKind::ApplicationRunning));

        // SoftwareVersion in EEPROM was updated to the newly booted firmware (001192)
        assert_eq!(&board.memory.eeprom[0x0E..0x15], b"001192\0");
        // Identity in RAM/UART1 was reloaded from EEPROM
        assert_eq!(board.identity.serial_number, "654321");
        assert_eq!(board.identity.hardware_version, "V02.01.02");
        assert_eq!(board.identity.week_year_production, "35W24");

        let _ = board.feed_bytes(BootPort::Uart1, b"RaspberryPiModeOK\r");
        let o = board.feed_bytes(BootPort::Uart1, b"SerialNumber?\rHardwareVersion?\r");
        let resp = String::from_utf8_lossy(&o.uart1_tx);
        assert!(resp.contains("SerialNumber:654321"));
        assert!(resp.contains("HardwareVersion:V02.01.02"));
    }

    #[test]
    fn uart0_jmp_countdown_blinks_leds_and_checks_0x3c000_nop_slide() {
        use crate::app_uart::build_uart0_ble_fc04_request;
        use crate::memory::APP_FLASH_LIMIT;

        let mut board = SimBoard::new(SimBoardConfig {
            timing: LifecycleTiming {
                uart0_jmp_delay: Duration::from_millis(1200),
                ..LifecycleTiming::fast_for_tests()
            },
            ..Default::default()
        });
        let fw = SimMemory::build_synthetic_app_image(82_000, "V01.19.02", 0xAA);
        board.memory.load_app_bytes(&fw).unwrap();

        // Trigger BLE FC 04 reg 35 -> Uart0JmpCountdown
        let o = board.feed_bytes(BootPort::Uart0, &build_uart0_ble_fc04_request(35));
        assert_eq!(o.phase_changed_to, Some(BoardPhaseKind::Uart0JmpCountdown));
        assert!(!o.leds.red && !o.leds.white && !o.leds.green); // slice 0: off

        let o = board.tick(Duration::from_millis(250)); // slice 1: on
        assert!(o.leds.red && o.leds.white && o.leds.green);

        let o = board.tick(Duration::from_millis(250)); // slice 2: off
        assert!(!o.leds.red && !o.leds.white && !o.leds.green);

        // Clean 0x3C000..0x3DFFF enters BootloaderActive
        let o = board.tick(Duration::from_millis(750));
        assert_eq!(o.phase_changed_to, Some(BoardPhaseKind::BootloaderActive));

        // Corrupt 0x3C000 gap: load_app_bytes clears stale bytes when loading smaller image
        board.memory.write_flash_nor(APP_FLASH_LIMIT, &[0x00, 0x00]);
        assert!(!board.memory.has_clean_jmp_slide());

        // Jump back to app, then try reg 35 with corrupted gap -> cannot enter bootloader cleanly
        board.force_enter_bootloader();
        let o = board.tick(Duration::from_millis(300));
        assert_eq!(o.phase_changed_to, Some(BoardPhaseKind::ApplicationRunning));
        let o = board.feed_bytes(BootPort::Uart0, &build_uart0_ble_fc04_request(35));
        assert_eq!(o.phase_changed_to, Some(BoardPhaseKind::Uart0JmpCountdown));
        let o = board.tick(Duration::from_millis(1250));
        assert_eq!(o.phase_changed_to, Some(BoardPhaseKind::ApplicationRunning));

        // load_app_bytes clears the stale bytes in 0x3C000..0x3DFFF
        board.memory.load_app_bytes(&fw).unwrap();
        assert!(board.memory.has_clean_jmp_slide());
    }
}
