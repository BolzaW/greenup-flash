use std::time::Duration;

use crate::faults::FaultConfig;
use crate::memory::{APP_FLASH_LIMIT, ATMEGA2560_SIGNATURE, FLASH_PAGE_BYTES, SimMemory};

pub const MESSAGE_START: u8 = 0x1B;
pub const TOKEN: u8 = 0x0E;

pub const CMD_SIGN_ON: u8 = 0x01;
pub const CMD_SET_PARAMETER: u8 = 0x02;
pub const CMD_GET_PARAMETER: u8 = 0x03;
pub const CMD_LOAD_ADDRESS: u8 = 0x06;
pub const CMD_ENTER_PROGMODE_ISP: u8 = 0x10;
pub const CMD_LEAVE_PROGMODE_ISP: u8 = 0x11;
pub const CMD_CHIP_ERASE_ISP: u8 = 0x12;
pub const CMD_PROGRAM_FLASH_ISP: u8 = 0x13;
pub const CMD_READ_FLASH_ISP: u8 = 0x14;
pub const CMD_PROGRAM_EEPROM_ISP: u8 = 0x15;
pub const CMD_READ_EEPROM_ISP: u8 = 0x16;
pub const CMD_READ_FUSE_ISP: u8 = 0x18;
pub const CMD_PROGRAM_LOCK_ISP: u8 = 0x19;
pub const CMD_READ_LOCK_ISP: u8 = 0x1A;
pub const CMD_READ_SIGNATURE_ISP: u8 = 0x1B;
pub const CMD_SPI_MULTI: u8 = 0x1D;
pub const CMD_LEGRAND_READY_UART0: u8 = 0xC9;

pub const STATUS_CMD_OK: u8 = 0x00;
pub const STATUS_CMD_TOUT: u8 = 0xC0;

pub const PARAM_HW_VER: u8 = 0x90;
pub const PARAM_SW_MAJOR: u8 = 0x91;
pub const PARAM_SW_MINOR: u8 = 0x92;

pub const STREAM_STATUS_OK: u8 = 0x00;
pub const STREAM_STATUS_BAD_XOR: u8 = 0x01;
pub const STREAM_STATUS_BAD_SEQ: u8 = 0x02;
pub const STREAM_STATUS_TIMEOUT: u8 = 0x03;
pub const STREAM_STATUS_MAINS_LOST: u8 = 0x04;
pub const STREAM_STATUS_EOF: u8 = 0xFF;

pub const STREAM_PACKET_SIZE: usize = 260;

/// Port série matériel du bootloader ATmega2560 (`UART0` = BLE / OTA, `UART1` = USB maintenance).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BootPort {
    Uart0,
    Uart1,
}

/// État simulé des voyants de façade 74HC595 pilotés par le bootloader.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct BootLeds {
    pub red: bool,
    pub white: bool,
    pub green: bool,
}

/// Réponse d'un port série particulier émise par le moteur bootloader.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PortBytes {
    pub port: BootPort,
    pub bytes: Vec<u8>,
}

/// Effet d'un pas d'exécution du moteur bootloader (octets à émettre + transitions d'état).
#[derive(Debug, Clone, Default)]
pub struct BootStepOutcome {
    pub tx: Vec<PortBytes>,
    pub exited_to_app: bool,
    pub leds: BootLeds,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ParseState {
    Start,
    GetSeqNum,
    GetMsgSize1,
    GetMsgSize2,
    GetToken,
    GetData,
    GetChecksum,
}

#[derive(Debug, Clone)]
struct OtaStreamState {
    expected_page: u16,
    stream_addr: usize,
    ff_tracker: u32,
    pkt_buf: Vec<u8>,
    last_token_was_eof: bool,
    idle_elapsed: Duration,
}

impl OtaStreamState {
    fn new() -> Self {
        Self {
            expected_page: 0,
            stream_addr: 0,
            ff_tracker: 1,
            pkt_buf: Vec::with_capacity(STREAM_PACKET_SIZE),
            last_token_was_eof: false,
            idle_elapsed: Duration::ZERO,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum BootPhase {
    /// Fenêtre initiale de scrutation parallèle UART0 / UART1 (~5 s).
    Arbitration { elapsed: Duration },
    /// Automate STK500v2 verrouillé sur le port actif.
    Stk500v2 {
        port: BootPort,
        first_uart0_byte: bool,
        awaiting_fast_exit_byte: bool,
        parse_state: ParseState,
        seq_num: u8,
        msg_len: u16,
        checksum: u8,
        msg_buf: Vec<u8>,
        idle_elapsed: Duration,
    },
    /// Mode streaming propriétaire Legrand sur UART0 (paquets bruts de 260 octets).
    Uart0OtaStream,
    /// Attente du retour secteur 230 V (`PC7 == 1`) après effacement d'urgence sur coupure secteur.
    WaitingMainsRestore,
    /// Bootloader terminé : prêt à sauter vers `0x0000`.
    Exited,
}

/// Délais internes du bootloader configurables (réels vs accélérés).
#[derive(Debug, Clone, Copy)]
pub struct BootTiming {
    /// Fenêtre d'attente de trafic UART0/UART1 au boot (`5001 ms` dans `bootloader.c`).
    pub boot_window: Duration,
    /// Délai d'inactivité mid-trame avant émission de la balise `0xC9` sur `UART0`.
    pub uart0_beacon_idle: Duration,
    /// Délai d'expiration de réception d'un bloc 260 octets en streaming OTA `UART0`.
    pub uart0_ota_rx_timeout: Duration,
}

impl BootTiming {
    pub fn realistic() -> Self {
        Self {
            boot_window: Duration::from_millis(5001),
            uart0_beacon_idle: Duration::from_millis(50),
            uart0_ota_rx_timeout: Duration::from_secs(5),
        }
    }

    pub fn fast_for_tests() -> Self {
        Self {
            boot_window: Duration::from_millis(250),
            uart0_beacon_idle: Duration::from_millis(20),
            uart0_ota_rx_timeout: Duration::from_millis(250),
        }
    }
}

/// Représentation fidèle de `bootloader/src/bootloader.c` (`0x3E000..0x3EFDB`).
#[derive(Debug, Clone)]
pub struct BootloaderEngine {
    phase: BootPhase,
    ota_state: OtaStreamState,
    address: u32,
    erase_addr: usize,
    leds: BootLeds,
    mains_present: bool,
    timing: BootTiming,
}

impl BootloaderEngine {
    pub fn new(mains_present: bool, timing: BootTiming) -> Self {
        Self {
            phase: BootPhase::Arbitration {
                elapsed: Duration::ZERO,
            },
            ota_state: OtaStreamState::new(),
            address: 0,
            erase_addr: 0,
            leds: BootLeds {
                red: mains_present,
                white: false,
                green: false,
            },
            mains_present,
            timing,
        }
    }

    pub fn active_port(&self) -> Option<BootPort> {
        match self.phase {
            BootPhase::Stk500v2 { port, .. } => Some(port),
            BootPhase::Uart0OtaStream => Some(BootPort::Uart0),
            BootPhase::Arbitration { .. } | BootPhase::WaitingMainsRestore | BootPhase::Exited => {
                None
            }
        }
    }

    pub fn is_ota_streaming(&self) -> bool {
        matches!(self.phase, BootPhase::Uart0OtaStream)
    }

    pub fn is_waiting_mains_restore(&self) -> bool {
        matches!(self.phase, BootPhase::WaitingMainsRestore)
    }

    pub fn leds(&self) -> BootLeds {
        self.leds
    }

    /// Met à jour l'état du signal secteur `PC7` (`MAINS_IS_PRESENT()`).
    pub fn set_mains_present(&mut self, present: bool, mem: &mut SimMemory) -> BootStepOutcome {
        let mut out = BootStepOutcome {
            leds: self.leds,
            ..Default::default()
        };
        self.mains_present = present;

        if !present && matches!(self.phase, BootPhase::Uart0OtaStream) {
            // Coupure secteur détectée pendant le streaming OTA : effacement complet immédiat
            mem.erase_application_flash();
            let ack = build_stream_ack(self.ota_state.expected_page, STREAM_STATUS_MAINS_LOST);
            out.tx.push(PortBytes {
                port: BootPort::Uart0,
                bytes: ack,
            });
            self.leds = BootLeds {
                red: false,
                white: false,
                green: false,
            };
            self.phase = BootPhase::WaitingMainsRestore;
            out.leds = self.leds;
        } else if present && matches!(self.phase, BootPhase::WaitingMainsRestore) {
            self.leds = BootLeds {
                red: true,
                white: false,
                green: false,
            };
            self.phase = BootPhase::Exited;
            out.leds = self.leds;
            out.exited_to_app = true;
        }

        out
    }

    /// Fait avancer l'horloge du bootloader (fenêtre d'arbitrage 5 s, balise `0xC9`, timeout OTA).
    pub fn tick(
        &mut self,
        dt: Duration,
        mem: &mut SimMemory,
        faults: &FaultConfig,
    ) -> BootStepOutcome {
        let mut out = BootStepOutcome {
            leds: self.leds,
            ..Default::default()
        };

        match &mut self.phase {
            BootPhase::Arbitration { elapsed } => {
                *elapsed += dt;
                if *elapsed >= self.timing.boot_window {
                    self.phase = BootPhase::Exited;
                    out.exited_to_app = true;
                }
            }
            BootPhase::Stk500v2 {
                port: BootPort::Uart0,
                parse_state,
                checksum,
                seq_num,
                msg_len,
                msg_buf,
                idle_elapsed,
                ..
            } => {
                if *parse_state != ParseState::Start && *parse_state != ParseState::GetData {
                    *idle_elapsed += dt;
                    if *idle_elapsed >= self.timing.uart0_beacon_idle {
                        // Balise propriétaire 0xC9 : 1B 01 00 01 0E C9 DC
                        out.tx.push(PortBytes {
                            port: BootPort::Uart0,
                            bytes: vec![
                                MESSAGE_START,
                                0x01,
                                0x00,
                                0x01,
                                TOKEN,
                                CMD_LEGRAND_READY_UART0,
                                0xDC,
                            ],
                        });
                        *parse_state = ParseState::Start;
                        *checksum = 0;
                        *seq_num = 0;
                        *msg_len = 0;
                        msg_buf.clear();
                        *idle_elapsed = Duration::ZERO;
                    }
                }
            }
            BootPhase::Uart0OtaStream => {
                if !self.mains_present {
                    return self.set_mains_present(false, mem);
                }
                self.ota_state.idle_elapsed += dt;
                if self.ota_state.idle_elapsed >= self.timing.uart0_ota_rx_timeout
                    || faults.force_ota_timeout
                {
                    mem.erase_application_flash();
                    let ack = build_stream_ack(self.ota_state.expected_page, STREAM_STATUS_TIMEOUT);
                    out.tx.push(PortBytes {
                        port: BootPort::Uart0,
                        bytes: ack,
                    });
                    self.leds = BootLeds {
                        red: true,
                        white: false,
                        green: false,
                    };
                    self.phase = BootPhase::Exited;
                    out.leds = self.leds;
                    out.exited_to_app = true;
                }
            }
            BootPhase::Stk500v2 {
                port: BootPort::Uart1,
                ..
            }
            | BootPhase::WaitingMainsRestore
            | BootPhase::Exited => {}
        }

        out
    }

    /// Injecte un flux d'octets reçus sur `port` (`UART0` ou `UART1`).
    pub fn feed_bytes(
        &mut self,
        port: BootPort,
        bytes: &[u8],
        mem: &mut SimMemory,
        faults: &FaultConfig,
    ) -> BootStepOutcome {
        let mut combined = BootStepOutcome {
            leds: self.leds,
            ..Default::default()
        };

        for &b in bytes {
            if matches!(
                self.phase,
                BootPhase::Exited | BootPhase::WaitingMainsRestore
            ) {
                break;
            }
            let step = self.feed_byte(port, b, mem, faults);
            combined.tx.extend(step.tx);
            combined.leds = step.leds;
            if step.exited_to_app {
                combined.exited_to_app = true;
                break;
            }
        }

        combined
    }

    fn feed_byte(
        &mut self,
        port: BootPort,
        b: u8,
        mem: &mut SimMemory,
        faults: &FaultConfig,
    ) -> BootStepOutcome {
        let mut out = BootStepOutcome {
            leds: self.leds,
            ..Default::default()
        };

        // 1. Verrouillage du premier port actif pendant la fenêtre d'arbitrage
        if matches!(self.phase, BootPhase::Arbitration { .. }) {
            self.leds = match port {
                BootPort::Uart0 => BootLeds {
                    red: false,
                    white: true,
                    green: false,
                },
                BootPort::Uart1 => BootLeds {
                    red: false,
                    white: false,
                    green: true,
                },
            };
            self.phase = BootPhase::Stk500v2 {
                port,
                first_uart0_byte: true,
                awaiting_fast_exit_byte: false,
                parse_state: ParseState::Start,
                seq_num: 0,
                msg_len: 0,
                checksum: 0,
                msg_buf: Vec::with_capacity(260),
                idle_elapsed: Duration::ZERO,
            };
            out.leds = self.leds;
        }

        // Ignorer tout trafic sur le port non verrouillé
        if self.active_port() != Some(port) {
            return out;
        }

        if matches!(self.phase, BootPhase::Uart0OtaStream) {
            return self.feed_ota_stream_byte(b, mem, faults);
        }

        // 2. Automate STK500v2
        let mut frame_to_exec: Option<(BootPort, u8, Vec<u8>, bool)> = None;
        if let BootPhase::Stk500v2 {
            port: active_port,
            first_uart0_byte,
            awaiting_fast_exit_byte,
            parse_state,
            seq_num,
            msg_len,
            checksum,
            msg_buf,
            idle_elapsed,
        } = &mut self.phase
        {
            *idle_elapsed = Duration::ZERO;

            if *awaiting_fast_exit_byte {
                *awaiting_fast_exit_byte = false;
                self.leds = BootLeds {
                    red: true,
                    white: false,
                    green: false,
                };
                out.leds = self.leds;
                frame_to_exec = Some((*active_port, *seq_num, vec![CMD_LEAVE_PROGMODE_ISP], true));
            } else {
                match *parse_state {
                    ParseState::Start => {
                        if b == MESSAGE_START {
                            *checksum = MESSAGE_START;
                            *parse_state = ParseState::GetSeqNum;
                        } else if *active_port == BootPort::Uart0 {
                            if b != 0x01 && *first_uart0_byte {
                                // Sortie rapide anti-blocage sur UART0 : attend 1 octet puis quitte
                                *awaiting_fast_exit_byte = true;
                            } else {
                                out.tx.push(PortBytes {
                                    port: BootPort::Uart0,
                                    bytes: vec![b],
                                });
                                *first_uart0_byte = false;
                            }
                        }
                    }
                    ParseState::GetSeqNum => {
                        *seq_num = b;
                        *checksum ^= b;
                        *parse_state = ParseState::GetMsgSize1;
                    }
                    ParseState::GetMsgSize1 => {
                        *msg_len = u16::from(b) << 8;
                        *checksum ^= b;
                        *parse_state = ParseState::GetMsgSize2;
                    }
                    ParseState::GetMsgSize2 => {
                        *msg_len |= u16::from(b);
                        *checksum ^= b;
                        *parse_state = ParseState::GetToken;
                    }
                    ParseState::GetToken => {
                        if b == TOKEN {
                            *checksum ^= b;
                            msg_buf.clear();
                            if *msg_len == 0 {
                                *parse_state = ParseState::GetChecksum;
                            } else {
                                *parse_state = ParseState::GetData;
                            }
                        } else {
                            *parse_state = ParseState::Start;
                        }
                    }
                    ParseState::GetData => {
                        msg_buf.push(b);
                        *checksum ^= b;
                        if msg_buf.len() >= usize::from(*msg_len) {
                            *parse_state = ParseState::GetChecksum;
                        }
                    }
                    ParseState::GetChecksum => {
                        let ok = b == *checksum;
                        *parse_state = ParseState::Start;
                        if ok && !msg_buf.is_empty() {
                            let body = std::mem::take(msg_buf);
                            frame_to_exec = Some((*active_port, *seq_num, body, false));
                        }
                    }
                }
            }
        }

        if let Some((p, seq, msg_buf, forced_leave)) = frame_to_exec {
            self.execute_stk500v2_command(p, seq, msg_buf, forced_leave, mem, faults, &mut out);
        }

        out
    }

    #[allow(clippy::too_many_arguments)]
    fn execute_stk500v2_command(
        &mut self,
        port: BootPort,
        seq: u8,
        mut msg_buf: Vec<u8>,
        forced_leave: bool,
        mem: &mut SimMemory,
        faults: &FaultConfig,
        out: &mut BootStepOutcome,
    ) {
        if faults.bootloader_silent {
            return;
        }

        let cmd = msg_buf[0];
        let mut send_stk_reply = true;
        let mut leave_boot = false;
        let mut reply_body: Vec<u8>;

        match cmd {
            CMD_SIGN_ON => {
                reply_body = Vec::with_capacity(11);
                reply_body.push(CMD_SIGN_ON);
                reply_body.push(STATUS_CMD_OK);
                reply_body.push(8);
                reply_body.extend_from_slice(b"AVRISP_2");
            }
            CMD_SET_PARAMETER | CMD_ENTER_PROGMODE_ISP => {
                reply_body = vec![cmd, STATUS_CMD_OK];
            }
            CMD_GET_PARAMETER => {
                let param_id = msg_buf.get(1).copied().unwrap_or(0);
                let val = match param_id {
                    PARAM_HW_VER => 0x0F,
                    PARAM_SW_MAJOR => 0x02,
                    PARAM_SW_MINOR => 0x0A,
                    _ => 0x00,
                };
                reply_body = vec![CMD_GET_PARAMETER, STATUS_CMD_OK, val];
            }
            CMD_LOAD_ADDRESS => {
                let word_addr = u32::from_be_bytes([
                    msg_buf.get(1).copied().unwrap_or(0),
                    msg_buf.get(2).copied().unwrap_or(0),
                    msg_buf.get(3).copied().unwrap_or(0),
                    msg_buf.get(4).copied().unwrap_or(0),
                ]);
                // Overflow 32 bits intentionnel (elimine le bit 31 positionne par avrdude > 128 Ko)
                self.address = word_addr.wrapping_shl(1) & 0x0003_FFFF;
                reply_body = vec![CMD_LOAD_ADDRESS, STATUS_CMD_OK];
            }
            CMD_LEAVE_PROGMODE_ISP => {
                if port == BootPort::Uart0 {
                    out.tx.push(PortBytes {
                        port: BootPort::Uart0,
                        bytes: vec![
                            MESSAGE_START,
                            seq,
                            0x00,
                            0x01,
                            TOKEN,
                            CMD_LEAVE_PROGMODE_ISP,
                            STATUS_CMD_OK,
                            0x05 ^ seq,
                        ],
                    });
                }
                // Quirk fidele sur UART1 : echo msg_buf[..msg_len] tel quel (ex: status=0x01 -> "unknown status 0x01")
                if forced_leave {
                    send_stk_reply = false;
                }
                reply_body = msg_buf;
                leave_boot = true;
            }
            CMD_CHIP_ERASE_ISP => {
                self.erase_addr = 0;
                reply_body = vec![CMD_CHIP_ERASE_ISP, STATUS_CMD_TOUT];
            }
            CMD_PROGRAM_FLASH_ISP | CMD_PROGRAM_EEPROM_ISP => {
                if port == BootPort::Uart0 {
                    if cmd != CMD_PROGRAM_FLASH_ISP {
                        // Ecriture EEPROM ignoree sur UART0
                        reply_body = msg_buf;
                    } else {
                        // Mode streaming OTA proprietaire Legrand sur UART0
                        mem.erase_application_flash();
                        out.tx.push(PortBytes {
                            port: BootPort::Uart0,
                            bytes: vec![
                                MESSAGE_START,
                                0x01,
                                0x00,
                                0x02,
                                TOKEN,
                                CMD_PROGRAM_FLASH_ISP,
                                STATUS_CMD_OK,
                                0x05,
                            ],
                        });
                        self.ota_state = OtaStreamState::new();
                        self.phase = BootPhase::Uart0OtaStream;
                        return;
                    }
                } else {
                    // Mode STK500v2 standard sur UART1
                    let num_bytes = u16::from_be_bytes([
                        msg_buf.get(1).copied().unwrap_or(0),
                        msg_buf.get(2).copied().unwrap_or(0),
                    ]) as usize;

                    if cmd == CMD_PROGRAM_FLASH_ISP {
                        if self.erase_addr < APP_FLASH_LIMIT {
                            mem.erase_page(self.erase_addr);
                            self.erase_addr += FLASH_PAGE_BYTES;
                        }
                        let payload_end = (10 + num_bytes).min(msg_buf.len());
                        let mut data = msg_buf[10..payload_end].to_vec();
                        if faults.corrupt_flash_write && !data.is_empty() && self.address == 0 {
                            data[0] ^= 0x55;
                        }
                        mem.write_flash_nor(self.address as usize, &data);
                        self.address = self.address.wrapping_add(num_bytes as u32) & 0x0003_FFFF;
                    } else {
                        let base_ee_addr = (self.address >> 1) as usize;
                        let payload_end = (10 + num_bytes).min(msg_buf.len());
                        for (offset, &b) in msg_buf[10..payload_end].iter().enumerate() {
                            let idx = (base_ee_addr + offset) % mem.eeprom.len();
                            mem.eeprom[idx] = b;
                        }
                        self.address =
                            self.address.wrapping_add((num_bytes as u32) << 1) & 0x0003_FFFF;
                    }

                    reply_body = vec![cmd, STATUS_CMD_OK];
                }
            }
            CMD_READ_FLASH_ISP | CMD_READ_EEPROM_ISP => {
                let num_bytes = u16::from_be_bytes([
                    msg_buf.get(1).copied().unwrap_or(0),
                    msg_buf.get(2).copied().unwrap_or(0),
                ]) as usize;
                reply_body = Vec::with_capacity(num_bytes + 3);
                reply_body.push(cmd);
                reply_body.push(STATUS_CMD_OK);

                if cmd == CMD_READ_FLASH_ISP {
                    let data = mem.read_flash(self.address as usize, num_bytes);
                    reply_body.extend_from_slice(&data);
                    self.address = self.address.wrapping_add(num_bytes as u32) & 0x0003_FFFF;
                } else {
                    for _ in 0..num_bytes {
                        let idx = (self.address as usize) % mem.eeprom.len();
                        reply_body.push(mem.eeprom[idx]);
                        self.address = self.address.wrapping_add(1);
                    }
                }
                reply_body.push(STATUS_CMD_OK);
            }
            CMD_READ_FUSE_ISP => {
                let b2 = msg_buf.get(2).copied().unwrap_or(0);
                let b3 = msg_buf.get(3).copied().unwrap_or(0);
                let val = if b2 == 0x50 {
                    if b3 == 0x08 {
                        mem.ext_fuse
                    } else {
                        mem.low_fuse
                    }
                } else {
                    mem.high_fuse
                };
                reply_body = vec![CMD_READ_FUSE_ISP, STATUS_CMD_OK, val, STATUS_CMD_OK];
            }
            CMD_PROGRAM_LOCK_ISP => {
                let val = msg_buf.get(4).copied().unwrap_or(0xFF) | 0xC3;
                mem.lock_bits = val;
                reply_body = vec![CMD_PROGRAM_LOCK_ISP, STATUS_CMD_OK, STATUS_CMD_OK];
            }
            CMD_READ_LOCK_ISP => {
                reply_body = vec![
                    CMD_READ_LOCK_ISP,
                    STATUS_CMD_OK,
                    mem.lock_bits,
                    STATUS_CMD_OK,
                ];
            }
            CMD_READ_SIGNATURE_ISP => {
                let sig_idx = msg_buf.get(4).copied().unwrap_or(0);
                let sig = match sig_idx {
                    0 => ATMEGA2560_SIGNATURE[0],
                    1 => ATMEGA2560_SIGNATURE[1],
                    _ => ATMEGA2560_SIGNATURE[2],
                };
                reply_body = vec![CMD_READ_SIGNATURE_ISP, STATUS_CMD_OK, sig, STATUS_CMD_OK];
            }
            CMD_SPI_MULTI => {
                let spi_cmd = msg_buf.get(4).copied().unwrap_or(0);
                let res = match spi_cmd {
                    0x30 => {
                        let addr_b = msg_buf.get(6).copied().unwrap_or(0);
                        match addr_b {
                            0 => ATMEGA2560_SIGNATURE[0],
                            1 => ATMEGA2560_SIGNATURE[1],
                            _ => ATMEGA2560_SIGNATURE[2],
                        }
                    }
                    0x50 => mem.low_fuse,
                    0x58 => mem.high_fuse,
                    _ => 0x00,
                };
                reply_body = vec![
                    CMD_SPI_MULTI,
                    STATUS_CMD_OK,
                    0x00,
                    spi_cmd,
                    0x00,
                    res,
                    STATUS_CMD_OK,
                ];
            }
            _ => {
                msg_buf.resize(2, 0);
                msg_buf[1] = STATUS_CMD_TOUT;
                reply_body = msg_buf;
            }
        }

        if send_stk_reply {
            out.tx.push(PortBytes {
                port,
                bytes: build_stk500v2_frame(seq, &reply_body),
            });
        }

        if leave_boot {
            self.phase = BootPhase::Exited;
            out.exited_to_app = true;
        }
    }

    fn feed_ota_stream_byte(
        &mut self,
        b: u8,
        mem: &mut SimMemory,
        faults: &FaultConfig,
    ) -> BootStepOutcome {
        let mut out = BootStepOutcome {
            leds: self.leds,
            ..Default::default()
        };

        if !self.mains_present {
            return self.set_mains_present(false, mem);
        }

        self.ota_state.idle_elapsed = Duration::ZERO;
        self.ota_state.pkt_buf.push(b);

        if b == 0xFF {
            if self.ota_state.ff_tracker != 0 {
                self.ota_state.ff_tracker = self.ota_state.ff_tracker.wrapping_add(1);
                if self.ota_state.ff_tracker > 255 {
                    self.ota_state.ff_tracker = 0xFFFF_FFFF;
                }
            }
        } else if self.ota_state.ff_tracker != 0 {
            self.ota_state.ff_tracker = 1;
        }

        if self.ota_state.pkt_buf.len() < STREAM_PACKET_SIZE {
            return out;
        }

        // Un bloc de 260 octets vient d'etre recu
        let pkt = std::mem::take(&mut self.ota_state.pkt_buf);
        self.ota_state.last_token_was_eof = pkt[259] == TOKEN;
        if !self.ota_state.last_token_was_eof {
            // Reboucle comme `while (msg_buf[259] != TOKEN)`
            return out;
        }

        // 1. Fin de fichier (256 octets 0xFF consecutifs detectes)
        if self.ota_state.ff_tracker == 0 {
            let ack = build_stream_ack(self.ota_state.expected_page, STREAM_STATUS_EOF);
            out.tx.push(PortBytes {
                port: BootPort::Uart0,
                bytes: ack,
            });
            self.leds = BootLeds {
                red: false,
                white: true,
                green: false,
            };
            self.phase = BootPhase::Stk500v2 {
                port: BootPort::Uart0,
                first_uart0_byte: false,
                awaiting_fast_exit_byte: false,
                parse_state: ParseState::Start,
                seq_num: 0,
                msg_len: 0,
                checksum: 0,
                msg_buf: Vec::with_capacity(260),
                idle_elapsed: Duration::ZERO,
            };
            out.leds = self.leds;
            return out;
        }

        // 2. Verification du XOR sur les octets 0..258
        let page_xor = pkt[..258].iter().fold(0u8, |acc, &x| acc ^ x);
        if pkt[258] != page_xor {
            let ack = build_stream_ack(self.ota_state.expected_page, STREAM_STATUS_BAD_XOR);
            out.tx.push(PortBytes {
                port: BootPort::Uart0,
                bytes: ack,
            });
            return out;
        }

        // 3. Verification du numero de sequence de page
        let rx_page = u16::from_be_bytes([pkt[0], pkt[1]]);
        if rx_page != self.ota_state.expected_page {
            let ack = build_stream_ack(self.ota_state.expected_page, STREAM_STATUS_BAD_SEQ);
            out.tx.push(PortBytes {
                port: BootPort::Uart0,
                bytes: ack,
            });
            return out;
        }

        // 4. Ecriture de la page de 256 octets en Flash (< 0x3C000)
        if self.ota_state.stream_addr + FLASH_PAGE_BYTES <= APP_FLASH_LIMIT {
            let mut page_data = pkt[2..258].to_vec();
            if faults.corrupt_flash_write && self.ota_state.stream_addr == 0 {
                page_data[0] ^= 0x55;
            }
            mem.write_flash_nor(self.ota_state.stream_addr, &page_data);
        }
        self.ota_state.stream_addr += FLASH_PAGE_BYTES;

        let ack = build_stream_ack(self.ota_state.expected_page, STREAM_STATUS_OK);
        out.tx.push(PortBytes {
            port: BootPort::Uart0,
            bytes: ack,
        });
        self.ota_state.expected_page = self.ota_state.expected_page.wrapping_add(1);
        out
    }
}

/// Construit une trame STK500v2 (AVR068) avec checksum XOR.
pub fn build_stk500v2_frame(seq: u8, body: &[u8]) -> Vec<u8> {
    let len = body.len() as u16;
    let mut frame = Vec::with_capacity(6 + body.len());
    frame.push(MESSAGE_START);
    frame.push(seq);
    frame.push((len >> 8) as u8);
    frame.push((len & 0xFF) as u8);
    frame.push(TOKEN);
    frame.extend_from_slice(body);
    let checksum = frame.iter().fold(0u8, |acc, &b| acc ^ b);
    frame.push(checksum);
    frame
}

/// Parse la première trame STK500v2 complète présente dans `raw`.
/// Retourne `(seq, body, checksum_ok, consumed_len)`.
pub fn parse_stk500v2_frame(raw: &[u8]) -> Option<(u8, Vec<u8>, bool, usize)> {
    let start = raw.iter().position(|&b| b == MESSAGE_START)?;
    let slice = &raw[start..];
    if slice.len() < 6 {
        return None;
    }
    let seq = slice[1];
    let size = u16::from_be_bytes([slice[2], slice[3]]) as usize;
    if slice[4] != TOKEN {
        return None;
    }
    let total = 5 + size + 1;
    if slice.len() < total {
        return None;
    }
    let body = slice[5..5 + size].to_vec();
    let expected_cs = slice[..total - 1].iter().fold(0u8, |acc, &b| acc ^ b);
    let actual_cs = slice[total - 1];
    Some((seq, body, expected_cs == actual_cs, start + total))
}

/// Construit un paquet de page 260 octets pour le protocole OTA streaming UART0 Legrand.
pub fn build_uart0_ota_packet(page_num: u16, page_data: &[u8; 256]) -> [u8; STREAM_PACKET_SIZE] {
    let mut pkt = [0u8; STREAM_PACKET_SIZE];
    pkt[0] = (page_num >> 8) as u8;
    pkt[1] = (page_num & 0xFF) as u8;
    pkt[2..258].copy_from_slice(page_data);
    pkt[258] = pkt[..258].iter().fold(0u8, |acc, &b| acc ^ b);
    pkt[259] = TOKEN;
    pkt
}

/// Construit un paquet EOF de 260 octets (`256 × 0xFF`) pour le streaming OTA UART0.
pub fn build_uart0_ota_eof_packet(page_num: u16) -> [u8; STREAM_PACKET_SIZE] {
    build_uart0_ota_packet(page_num, &[0xFFu8; 256])
}

/// Construit la réponse courte de 4 octets du streaming OTA UART0.
pub fn build_stream_ack(expected_page: u16, status: u8) -> Vec<u8> {
    let hi = (expected_page >> 8) as u8;
    let lo = (expected_page & 0xFF) as u8;
    vec![hi, lo, status, status ^ lo]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tx_for(out: &BootStepOutcome, port: BootPort) -> Vec<u8> {
        out.tx
            .iter()
            .filter(|p| p.port == port)
            .flat_map(|p| p.bytes.iter().copied())
            .collect()
    }

    #[test]
    fn uart1_stk500v2_programming_above_128kb_and_leave_quirk() {
        let mut mem = SimMemory::new();
        let mut boot = BootloaderEngine::new(true, BootTiming::fast_for_tests());
        let faults = FaultConfig::default();

        // Reveil par 0x00 puis SIGN_ON
        let o = boot.feed_bytes(BootPort::Uart1, &[0x00], &mut mem, &faults);
        assert!(tx_for(&o, BootPort::Uart1).is_empty());
        assert_eq!(boot.active_port(), Some(BootPort::Uart1));
        assert!(boot.leds().green);

        let sign_on = build_stk500v2_frame(1, &[CMD_SIGN_ON]);
        let o = boot.feed_bytes(BootPort::Uart1, &sign_on, &mut mem, &faults);
        let (_, body, ok, _) = parse_stk500v2_frame(&tx_for(&o, BootPort::Uart1)).unwrap();
        assert!(ok);
        assert_eq!(body, b"\x01\x00\x08AVRISP_2");

        // CHIP_ERASE renvoie STATUS_CMD_TOUT (0xC0)
        let erase = build_stk500v2_frame(2, &[CMD_CHIP_ERASE_ISP, 0, 0]);
        let o = boot.feed_bytes(BootPort::Uart1, &erase, &mut mem, &faults);
        let (_, body, _, _) = parse_stk500v2_frame(&tx_for(&o, BootPort::Uart1)).unwrap();
        assert_eq!(body, vec![CMD_CHIP_ERASE_ISP, STATUS_CMD_TOUT]);

        // LOAD_ADDRESS avec bit 31 active (> 128 Ko) : adresse octet 0x20000 (adresse mot 0x10000)
        let word_addr: u32 = 0x8001_0000;
        let wb = word_addr.to_be_bytes();
        let load = build_stk500v2_frame(3, &[CMD_LOAD_ADDRESS, wb[0], wb[1], wb[2], wb[3]]);
        let o = boot.feed_bytes(BootPort::Uart1, &load, &mut mem, &faults);
        let (_, body, _, _) = parse_stk500v2_frame(&tx_for(&o, BootPort::Uart1)).unwrap();
        assert_eq!(body, vec![CMD_LOAD_ADDRESS, STATUS_CMD_OK]);

        // PROGRAM_FLASH_ISP de 256 octets a 0x20000
        let mut prog = vec![CMD_PROGRAM_FLASH_ISP, 0x01, 0x00, 0, 0, 0, 0, 0, 0, 0];
        prog.extend((0u8..=255u8).collect::<Vec<u8>>());
        let prog_frame = build_stk500v2_frame(4, &prog);
        let o = boot.feed_bytes(BootPort::Uart1, &prog_frame, &mut mem, &faults);
        let (_, body, _, _) = parse_stk500v2_frame(&tx_for(&o, BootPort::Uart1)).unwrap();
        assert_eq!(body, vec![CMD_PROGRAM_FLASH_ISP, STATUS_CMD_OK]);

        // Relecture a 0x20000
        let o = boot.feed_bytes(BootPort::Uart1, &load, &mut mem, &faults);
        assert!(!tx_for(&o, BootPort::Uart1).is_empty());
        let read_cmd = build_stk500v2_frame(5, &[CMD_READ_FLASH_ISP, 0x01, 0x00, 0x20]);
        let o = boot.feed_bytes(BootPort::Uart1, &read_cmd, &mut mem, &faults);
        let (_, body, ok, _) = parse_stk500v2_frame(&tx_for(&o, BootPort::Uart1)).unwrap();
        assert!(ok);
        assert_eq!(body[0], CMD_READ_FLASH_ISP);
        assert_eq!(body[1], STATUS_CMD_OK);
        assert_eq!(&body[2..258], (0u8..=255u8).collect::<Vec<u8>>().as_slice());
        assert_eq!(body[258], STATUS_CMD_OK);

        // Quirk LEAVE_PROGMODE_ISP sur UART1 : echo msg_buf[1] = 0x01
        let leave = build_stk500v2_frame(6, &[CMD_LEAVE_PROGMODE_ISP, 0x01, 0x01]);
        let o = boot.feed_bytes(BootPort::Uart1, &leave, &mut mem, &faults);
        assert!(o.exited_to_app);
        let (_, body, ok, _) = parse_stk500v2_frame(&tx_for(&o, BootPort::Uart1)).unwrap();
        assert!(ok);
        assert_eq!(body, vec![CMD_LEAVE_PROGMODE_ISP, 0x01, 0x01]);
    }

    #[test]
    fn uart0_ota_streaming_happy_path_errors_and_mains_loss() {
        let mut mem = SimMemory::new();
        let faults = FaultConfig::default();
        let mut boot = BootloaderEngine::new(true, BootTiming::fast_for_tests());

        // Verrouillage UART0 avec SIGN_ON
        let o = boot.feed_bytes(
            BootPort::Uart0,
            &build_stk500v2_frame(1, &[CMD_SIGN_ON]),
            &mut mem,
            &faults,
        );
        assert_eq!(boot.active_port(), Some(BootPort::Uart0));
        assert!(boot.leds().white);
        assert!(!tx_for(&o, BootPort::Uart0).is_empty());

        // Balise 0xC9 si trame incomplete (apres 0x1B seul)
        let _ = boot.feed_bytes(BootPort::Uart0, &[MESSAGE_START], &mut mem, &faults);
        let o = boot.tick(Duration::from_millis(25), &mut mem, &faults);
        assert_eq!(
            tx_for(&o, BootPort::Uart0),
            vec![0x1B, 0x01, 0x00, 0x01, 0x0E, 0xC9, 0xDC]
        );

        // Demarrage streaming OTA via CMD_PROGRAM_FLASH_ISP
        let o = boot.feed_bytes(
            BootPort::Uart0,
            &build_stk500v2_frame(2, &[CMD_PROGRAM_FLASH_ISP, 0, 0, 0]),
            &mut mem,
            &faults,
        );
        assert!(boot.is_ota_streaming());
        assert_eq!(
            tx_for(&o, BootPort::Uart0),
            vec![0x1B, 0x01, 0x00, 0x02, 0x0E, 0x13, 0x00, 0x05]
        );

        // Page 0 avec mauvais XOR -> status 0x01
        let mut bad_xor = build_uart0_ota_packet(0, &[0x42u8; 256]);
        bad_xor[258] ^= 0x01;
        let o = boot.feed_bytes(BootPort::Uart0, &bad_xor, &mut mem, &faults);
        assert_eq!(tx_for(&o, BootPort::Uart0), vec![0x00, 0x00, 0x01, 0x01]);

        // Page 1 au lieu de 0 -> status 0x02
        let bad_seq = build_uart0_ota_packet(1, &[0x42u8; 256]);
        let o = boot.feed_bytes(BootPort::Uart0, &bad_seq, &mut mem, &faults);
        assert_eq!(tx_for(&o, BootPort::Uart0), vec![0x00, 0x00, 0x02, 0x02]);

        // Page 0 valide -> status 0x00
        let page0 = build_uart0_ota_packet(0, &[0xA5u8; 256]);
        let o = boot.feed_bytes(BootPort::Uart0, &page0, &mut mem, &faults);
        assert_eq!(tx_for(&o, BootPort::Uart0), vec![0x00, 0x00, 0x00, 0x00]);
        assert_eq!(mem.read_flash(0, 4), vec![0xA5; 4]);

        // Trame EOF (256 x 0xFF) -> status 0xFF, retour STK500v2
        let eof = build_uart0_ota_eof_packet(1);
        let o = boot.feed_bytes(BootPort::Uart0, &eof, &mut mem, &faults);
        assert_eq!(tx_for(&o, BootPort::Uart0), vec![0x00, 0x01, 0xFF, 0xFE]);
        assert!(!boot.is_ota_streaming());

        // LEAVE_PROGMODE_ISP sur UART0
        let leave = build_stk500v2_frame(3, &[CMD_LEAVE_PROGMODE_ISP, 0x01, 0x01]);
        let o = boot.feed_bytes(BootPort::Uart0, &leave, &mut mem, &faults);
        assert!(o.exited_to_app);
        let tx = tx_for(&o, BootPort::Uart0);
        assert!(tx.starts_with(&[0x1B, 0x03, 0x00, 0x01, 0x0E, 0x11, 0x00, 0x05 ^ 0x03]));

        // Coupure secteur pendant streaming OTA -> effacement complet + attente retour secteur
        let mut boot2 = BootloaderEngine::new(true, BootTiming::fast_for_tests());
        let _ = boot2.feed_bytes(
            BootPort::Uart0,
            &build_stk500v2_frame(1, &[CMD_PROGRAM_FLASH_ISP, 0, 0, 0]),
            &mut mem,
            &faults,
        );
        let _ = boot2.feed_bytes(BootPort::Uart0, &page0, &mut mem, &faults);
        assert_eq!(mem.read_flash(0, 1), vec![0xA5]);

        let o = boot2.set_mains_present(false, &mut mem);
        assert!(boot2.is_waiting_mains_restore());
        assert_eq!(tx_for(&o, BootPort::Uart0), vec![0x00, 0x01, 0x04, 0x05]);
        assert_eq!(mem.read_flash(0, 1), vec![0xFF]); // Effacement complet !
        let o = boot2.set_mains_present(true, &mut mem);
        assert!(o.exited_to_app);
        assert!(o.leds.red);
    }

    #[test]
    fn uart0_fast_exit_on_non_stk_traffic() {
        let mut mem = SimMemory::new();
        let faults = FaultConfig::default();
        let mut boot = BootloaderEngine::new(true, BootTiming::fast_for_tests());

        // Trafic ASCII aleatoire au reveil sur UART0 : attend 1 octet puis force sortie
        let o1 = boot.feed_bytes(BootPort::Uart0, b"A", &mut mem, &faults);
        assert!(!o1.exited_to_app);
        let o2 = boot.feed_bytes(BootPort::Uart0, b"B", &mut mem, &faults);
        assert!(o2.exited_to_app);
        assert!(o2.leds.red);
        assert!(!o2.leds.white);
    }
}
