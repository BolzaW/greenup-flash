use std::time::Duration;

use crate::app_uart::{
    AppUartState, BoardIdentity, FirmwareProfile, KnownFirmwareEntry, builtin_firmware_catalog,
    identify_firmware_in_flash,
};
use crate::faults::FaultConfig;
use crate::memory::SimMemory;
use crate::stk500v2::{BootLeds, BootPort, BootTiming, BootloaderEngine};

/// Profil temporel du simulateur (fidèle au matériel réel ou accéléré pour les tests).
#[derive(Debug, Clone, Copy)]
pub struct LifecycleTiming {
    /// Durée du Watchdog `WDTO_8S` après `0x1B` sur `UART1` (~8,2 s réels sur ATmega2560 à 5 V).
    pub wdt_reboot_delay: Duration,
    /// Délai de clignotement LEDs avant `asm("jmp 0x3C000")` sur `UART0` (~1,5 s réels).
    pub uart0_jmp_delay: Duration,
    /// Délais internes du bootloader (`boot_window`, balise `0xC9`, timeout OTA).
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

/// Phase courante de l'ATmega2560 simulé.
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

/// Résultat d'un pas de simulation (`feed_bytes` ou `tick`).
#[derive(Debug, Clone, Default)]
pub struct SimStepOutcome {
    pub uart0_tx: Vec<u8>,
    pub uart1_tx: Vec<u8>,
    pub leds: BootLeds,
    pub phase_changed_to: Option<BoardPhaseKind>,
}

/// Configuration de démarrage d'une carte simulée.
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

/// Simulateur complet en mémoire de la carte ATmega2560 (Application + Watchdog + Bootloader UART0/UART1 + Flash).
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

        Self {
            memory: SimMemory::new(),
            identity: config.identity,
            fallback_firmware: config.initial_firmware,
            catalog,
            faults: FaultConfig::default(),
            timing: config.timing,
            mains_present: config.mains_present,
            lifecycle,
        }
    }

    /// Enregistre un firmware synthétique (ou local) dans le catalogue de reconnaissance post-flash.
    pub fn register_firmware(&mut self, bytes: &[u8], profile: FirmwareProfile) {
        self.catalog.push(KnownFirmwareEntry {
            size: bytes.len(),
            sha256: crate::memory::sha256_hex(bytes),
            profile,
        });
    }

    /// Charge des octets applicatifs en Flash et met à jour le profil courant si en mode Application.
    pub fn load_app_image(&mut self, bytes: &[u8], profile: FirmwareProfile) -> Result<(), String> {
        self.memory.load_app_bytes(bytes)?;
        self.register_firmware(bytes, profile.clone());
        self.fallback_firmware = profile.clone();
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
            LifecycleState::Uart0JmpCountdown { .. } => BootLeds {
                red: false,
                white: false,
                green: false,
            },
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

    /// Force l'entrée immédiate en bootloader (équivalent d'un reset matériel ou saut `0x3C000`).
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
                        self.lifecycle = LifecycleState::Bootloader(BootloaderEngine::new(
                            self.mains_present,
                            self.timing.boot,
                        ));
                        out.phase_changed_to = Some(BoardPhaseKind::BootloaderActive);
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
                // Silence radio pendant le compte à rebours du reboot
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
            JumpToApp,
        }

        let mut transition = NextTransition::None;

        match &mut self.lifecycle {
            LifecycleState::Application(_) => {}
            LifecycleState::WatchdogCountdown { elapsed, target } => {
                *elapsed += dt;
                if *elapsed >= *target {
                    transition = NextTransition::EnterBootloader;
                }
            }
            LifecycleState::Uart0JmpCountdown { elapsed, target } => {
                *elapsed += dt;
                if *elapsed >= *target {
                    transition = NextTransition::EnterBootloader;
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
            NextTransition::JumpToApp => {
                out.phase_changed_to = Some(self.jump_to_0x0000());
            }
        }

        out.leds = self.current_leds();
        out
    }

    /// Simule l'instruction `ijmp 0x0000` en fin de bootloader :
    /// si la Flash applicative est vierge (`0xFFFF`), glisse de nouveau dans le bootloader `0x3E000` ;
    /// sinon identifie le firmware présent en Flash et redémarre en `ApplicationRunning`.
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

        // Silence pendant WDT
        let o = board.feed_bytes(BootPort::Uart1, b"ping\r");
        assert!(o.uart1_tx.is_empty());

        // Expiration WDT -> BootloaderActive
        let o = board.tick(Duration::from_millis(70));
        assert_eq!(o.phase_changed_to, Some(BoardPhaseKind::BootloaderActive));
        assert!(o.leds.red);

        // 2. Reveil 0x00 + SIGN_ON + ecriture de fw_new page par page + LEAVE_PROGMODE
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

        // 3. Nouveau firmware actif : SoftwareVersion? et About? reflectent fw_new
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

        // Aucun trafic pendant la fenetre de boot -> saut en Application
        let o = board.tick(Duration::from_millis(300));
        assert_eq!(o.phase_changed_to, Some(BoardPhaseKind::ApplicationRunning));

        // Si Flash vierge (vecteur reset 0xFFFF), le saut en 0x0000 glisse a nouveau en bootloader
        board.force_enter_bootloader();
        board.memory.erase_application_flash();
        let o = board.tick(Duration::from_millis(300));
        assert_eq!(o.phase_changed_to, Some(BoardPhaseKind::BootloaderActive));
    }
}
