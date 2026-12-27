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
/// Usable capacity of the fixed stack `msg_buf` in `bootloader.hex` (`Y+1..=Y+285` before locals at `Y+286`).
pub const STK_MSG_BUF_CAPACITY: usize = 285;

/// Hardware serial port of the ATmega2560 bootloader (`UART0` = BLE / OTA, `UART1` = USB maintenance).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BootPort {
    Uart0,
    Uart1,
}

/// Simulated state of the 74HC595 front-panel LEDs driven by the bootloader.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct BootLeds {
    pub red: bool,
    pub white: bool,
    pub green: bool,
}

/// Response for a particular serial port emitted by the bootloader engine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PortBytes {
    pub port: BootPort,
    pub bytes: Vec<u8>,
}

/// Effect of one execution step of the bootloader engine (bytes to emit + state transitions).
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
    /// Initial parallel polling window on UART0 / UART1 (~5 s).
    Arbitration { elapsed: Duration },
    /// STK500v2 state machine locked on the active port.
    Stk500v2 {
        port: BootPort,
        awaiting_fast_exit_byte: bool,
        parse_state: ParseState,
        seq_num: u8,
        msg_len: u16,
        checksum: u8,
        msg_buf: Vec<u8>,
        idle_elapsed: Duration,
    },
    /// Legrand proprietary streaming mode on UART0 (raw 260-byte packets).
    Uart0OtaStream,
    /// Waiting for the 230 V mains to return (`PC7 == 1`) after an emergency erase on mains loss.
    WaitingMainsRestore,
    /// Bootloader finished: ready to jump to `0x0000`.
    Exited,
}

/// Configurable internal bootloader delays (real vs accelerated).
#[derive(Debug, Clone, Copy)]
pub struct BootTiming {
    /// Window waiting for UART0/UART1 traffic at boot (`5001 ms` in `bootloader.c`).
    pub boot_window: Duration,
    /// Mid-frame inactivity delay before emitting the `0xC9` beacon on `UART0`.
    pub uart0_beacon_idle: Duration,
    /// Receive timeout for a 260-byte block in `UART0` OTA streaming.
    pub uart0_ota_rx_timeout: Duration,
}

impl BootTiming {
    pub fn realistic() -> Self {
        Self {
            boot_window: Duration::from_millis(5001),
            // 10 000 iterations * 20 cycles @ 16 MHz (`bootloader.hex` 0x3E40A..0x3E430)
            uart0_beacon_idle: Duration::from_micros(12_500),
            // 2 000 000 iterations * 23 cycles @ 16 MHz (`bootloader.hex` 0x3E89E..0x3E8CC)
            uart0_ota_rx_timeout: Duration::from_millis(2875),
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

/// Faithful representation of `bootloader/src/bootloader.c` (`0x3E000..0x3EFDB`).
#[derive(Debug, Clone)]
pub struct BootloaderEngine {
    phase: BootPhase,
    ota_state: OtaStreamState,
    first_uart0_byte: bool,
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
            first_uart0_byte: true,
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

    /// Updates the state of the `PC7` mains signal (`MAINS_IS_PRESENT()`).
    pub fn set_mains_present(&mut self, present: bool, mem: &mut SimMemory) -> BootStepOutcome {
        let mut out = BootStepOutcome {
            leds: self.leds,
            ..Default::default()
        };
        self.mains_present = present;

        if !present && matches!(self.phase, BootPhase::Uart0OtaStream) {
            // Mains loss detected during OTA streaming: immediate full erase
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

    /// Advances the bootloader clock (5 s arbitration window, `0xC9` beacon, OTA timeout).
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
                        // Proprietary 0xC9 beacon: 1B 01 00 01 0E C9 DC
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

    /// Injects a stream of received bytes on `port` (`UART0` or `UART1`).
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

        // 1. Lock onto the first active port during the arbitration window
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
                awaiting_fast_exit_byte: false,
                parse_state: ParseState::Start,
                seq_num: 0,
                msg_len: 0,
                checksum: 0,
                msg_buf: Vec::with_capacity(STK_MSG_BUF_CAPACITY),
                idle_elapsed: Duration::ZERO,
            };
            out.leds = self.leds;
        }

        // Ignore any traffic on the unlocked port
        if self.active_port() != Some(port) {
            return out;
        }

        if matches!(self.phase, BootPhase::Uart0OtaStream) {
            return self.feed_ota_stream_byte(b, mem, faults);
        }

        // 2. STK500v2 state machine
        let mut frame_to_exec: Option<(BootPort, u8, Vec<u8>, bool)> = None;
        if let BootPhase::Stk500v2 {
            port: active_port,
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
                            if b != 0x01 && self.first_uart0_byte {
                                // Fast anti-lockup exit on UART0: waits for 1 byte then leaves
                                *awaiting_fast_exit_byte = true;
                            } else {
                                out.tx.push(PortBytes {
                                    port: BootPort::Uart0,
                                    bytes: vec![b],
                                });
                                self.first_uart0_byte = false;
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
                        // Faithful to bootloader.hex (0x3E552..0x3E568): msg_len == 0 never enters
                        // GetChecksum cleanly (it wraps rx_idx in GetData and crashes), and
                        // msg_len > 285 overflows the stack msg_buf.
                        if b == TOKEN
                            && *msg_len > 0
                            && usize::from(*msg_len) <= STK_MSG_BUF_CAPACITY
                        {
                            *checksum ^= b;
                            msg_buf.clear();
                            *parse_state = ParseState::GetData;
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
        let send_stk_reply = true;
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
                // Intentional 32-bit overflow (drops bit 31 set by avrdude for > 128 KB)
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
                // Faithful quirk on UART1: echoes msg_buf[..msg_len] as is (e.g. status=0x01 -> "unknown status 0x01").
                // On UART0 fast exit (`forced_leave`), msg_len == 0 so bootloader.hex (0x3EF68 -> 0x3EEE4)
                // also emits an empty STK500v2 frame (1B <seq> 00 00 0E <15^seq>) after the fixed 0x11 ACK.
                reply_body = if forced_leave { Vec::new() } else { msg_buf };
                leave_boot = true;
            }
            CMD_CHIP_ERASE_ISP => {
                self.erase_addr = 0;
                reply_body = vec![CMD_CHIP_ERASE_ISP, STATUS_CMD_TOUT];
            }
            CMD_PROGRAM_FLASH_ISP | CMD_PROGRAM_EEPROM_ISP => {
                if port == BootPort::Uart0 {
                    if cmd != CMD_PROGRAM_FLASH_ISP {
                        // EEPROM write ignored on UART0
                        reply_body = msg_buf;
                    } else {
                        // Legrand proprietary OTA streaming mode on UART0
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
                        if !self.mains_present {
                            // Faithful quirk of bootloader.hex (0x3E84E -> 0x3EEBE -> 0x3EEDA -> 0x3EEE4):
                            // if PC7 == 0 at loop entry (ff_tracker == 1), it aborts OTA immediately
                            // back to STK500v2 with seq=2 and [0x13, 0x00] instead of entering WaitingMainsRestore.
                            out.tx.push(PortBytes {
                                port: BootPort::Uart0,
                                bytes: build_stk500v2_frame(
                                    0x02,
                                    &[CMD_PROGRAM_FLASH_ISP, STATUS_CMD_OK],
                                ),
                            });
                            return;
                        }
                        self.ota_state = OtaStreamState::new();
                        self.phase = BootPhase::Uart0OtaStream;
                        return;
                    }
                } else {
                    // Standard STK500v2 mode on UART1
                    let num_bytes = u16::from_be_bytes([
                        msg_buf.get(1).copied().unwrap_or(0),
                        msg_buf.get(2).copied().unwrap_or(0),
                    ]) as usize;

                    if cmd == CMD_PROGRAM_FLASH_ISP {
                        // Faithful to bootloader.hex (0x3ED7A): `num_bytes -= 2; breq done`
                        // wraps 65536 bytes (crashes) if `num_bytes == 0` or odd.
                        if num_bytes == 0 || !num_bytes.is_multiple_of(2) {
                            return;
                        }
                        if self.erase_addr < APP_FLASH_LIMIT {
                            mem.erase_page(self.erase_addr);
                            self.erase_addr += FLASH_PAGE_BYTES;
                        }
                        let payload = if msg_buf.len() > 10 {
                            let payload_end = (10 + num_bytes).min(msg_buf.len());
                            &msg_buf[10..payload_end]
                        } else {
                            &[]
                        };
                        let mut data = payload.to_vec();
                        if faults.corrupt_flash_write && !data.is_empty() && self.address == 0 {
                            data[0] ^= 0x55;
                        }
                        // Emulate ATmega2560 256-byte SPM temporary page buffer wrapping
                        // within the page aligned to `start_addr`.
                        let page_base = (self.address as usize) & !(FLASH_PAGE_BYTES - 1);
                        let mut spm_buf = [0xFFu8; FLASH_PAGE_BYTES];
                        for (i, &b) in data.iter().enumerate() {
                            let off = ((self.address as usize) + i) & (FLASH_PAGE_BYTES - 1);
                            spm_buf[off] = b;
                        }
                        mem.write_flash_nor(page_base, &spm_buf);
                        self.address = self.address.wrapping_add(num_bytes as u32) & 0x0003_FFFF;
                    } else {
                        let base_ee_addr = (self.address >> 1) as usize;
                        let payload = if msg_buf.len() > 10 {
                            let payload_end = (10 + num_bytes).min(msg_buf.len());
                            &msg_buf[10..payload_end]
                        } else {
                            &[]
                        };
                        for (offset, &b) in payload.iter().enumerate() {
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
                // On real hardware `reply_len = num_bytes + 3` overflows the 285-byte stack `msg_buf`,
                // and `bootloader.hex` (0x3EE46, 0x3EE84) wraps 65536 bytes when `num_bytes == 0`
                // (or odd on Flash reads).
                if num_bytes == 0
                    || (cmd == CMD_READ_FLASH_ISP && !num_bytes.is_multiple_of(2))
                    || num_bytes + 3 > STK_MSG_BUF_CAPACITY
                {
                    return;
                }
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
                // AVR lock bits follow NOR semantics: SPM can only clear bits from 1 to 0.
                let val = msg_buf.get(4).copied().unwrap_or(0xFF) | 0xC3;
                mem.lock_bits &= val;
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
            // Faithful quirk of bootloader.c (0x3E90E..0x3E930): increments unconditionally
            // even when ff_tracker == 0, so 257+ consecutive 0xFF bytes wrap 0 back to 1.
            self.ota_state.ff_tracker = self.ota_state.ff_tracker.wrapping_add(1);
            if self.ota_state.ff_tracker > 255 {
                self.ota_state.ff_tracker = 0xFFFF_FFFF;
            }
        } else if self.ota_state.ff_tracker != 0 {
            self.ota_state.ff_tracker = 1;
        }

        if self.ota_state.pkt_buf.len() < STREAM_PACKET_SIZE {
            return out;
        }

        // A 260-byte block has just been received
        let pkt = std::mem::take(&mut self.ota_state.pkt_buf);
        self.ota_state.last_token_was_eof = pkt[259] == TOKEN;
        if !self.ota_state.last_token_was_eof {
            // Loops back like `while (msg_buf[259] != TOKEN)`
            return out;
        }

        // 1. End of file (256 consecutive 0xFF bytes detected)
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
                awaiting_fast_exit_byte: false,
                parse_state: ParseState::Start,
                // Faithful to bootloader.hex (0x3ECD8): seq_num is reset to 2 after OTA EOF,
                // while first_uart0_byte stays unchanged (only cleared by a non-0x1B echo).
                seq_num: 2,
                msg_len: 0,
                checksum: 0,
                msg_buf: Vec::with_capacity(STK_MSG_BUF_CAPACITY),
                idle_elapsed: Duration::ZERO,
            };
            out.leds = self.leds;
            return out;
        }

        // 2. XOR check over bytes 0..258
        let page_xor = pkt[..258].iter().fold(0u8, |acc, &x| acc ^ x);
        if pkt[258] != page_xor {
            let ack = build_stream_ack(self.ota_state.expected_page, STREAM_STATUS_BAD_XOR);
            out.tx.push(PortBytes {
                port: BootPort::Uart0,
                bytes: ack,
            });
            return out;
        }

        // 3. Page sequence number check
        let rx_page = u16::from_be_bytes([pkt[0], pkt[1]]);
        if rx_page != self.ota_state.expected_page {
            let ack = build_stream_ack(self.ota_state.expected_page, STREAM_STATUS_BAD_SEQ);
            out.tx.push(PortBytes {
                port: BootPort::Uart0,
                bytes: ack,
            });
            return out;
        }

        // 4. Write the 256-byte page to Flash (no < 0x3C000 check in bootloader.c;
        //    only hardware bootloader protection >= 0x3E000 in write_flash_nor applies)
        let mut page_data = pkt[2..258].to_vec();
        if faults.corrupt_flash_write && self.ota_state.stream_addr == 0 {
            page_data[0] ^= 0x55;
        }
        mem.write_flash_nor(self.ota_state.stream_addr, &page_data);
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

/// Builds an STK500v2 frame (AVR068) with XOR checksum.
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

/// Parses the first complete STK500v2 frame present in `raw`.
/// Returns `(seq, body, checksum_ok, consumed_len)`.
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

/// Builds a 260-byte page packet for the Legrand UART0 OTA streaming protocol.
pub fn build_uart0_ota_packet(page_num: u16, page_data: &[u8; 256]) -> [u8; STREAM_PACKET_SIZE] {
    let mut pkt = [0u8; STREAM_PACKET_SIZE];
    pkt[0] = (page_num >> 8) as u8;
    pkt[1] = (page_num & 0xFF) as u8;
    pkt[2..258].copy_from_slice(page_data);
    pkt[258] = pkt[..258].iter().fold(0u8, |acc, &b| acc ^ b);
    pkt[259] = TOKEN;
    pkt
}

/// Builds a 260-byte EOF packet (`256 × 0xFF`) for UART0 OTA streaming.
pub fn build_uart0_ota_eof_packet(page_num: u16) -> [u8; STREAM_PACKET_SIZE] {
    build_uart0_ota_packet(page_num, &[0xFFu8; 256])
}

/// Builds the short 4-byte response of UART0 OTA streaming.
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

        // Wake-up with 0x00 then SIGN_ON
        let o = boot.feed_bytes(BootPort::Uart1, &[0x00], &mut mem, &faults);
        assert!(tx_for(&o, BootPort::Uart1).is_empty());
        assert_eq!(boot.active_port(), Some(BootPort::Uart1));
        assert!(boot.leds().green);

        let sign_on = build_stk500v2_frame(1, &[CMD_SIGN_ON]);
        let o = boot.feed_bytes(BootPort::Uart1, &sign_on, &mut mem, &faults);
        let (_, body, ok, _) = parse_stk500v2_frame(&tx_for(&o, BootPort::Uart1)).unwrap();
        assert!(ok);
        assert_eq!(body, b"\x01\x00\x08AVRISP_2");

        // CHIP_ERASE returns STATUS_CMD_TOUT (0xC0)
        let erase = build_stk500v2_frame(2, &[CMD_CHIP_ERASE_ISP, 0, 0]);
        let o = boot.feed_bytes(BootPort::Uart1, &erase, &mut mem, &faults);
        let (_, body, _, _) = parse_stk500v2_frame(&tx_for(&o, BootPort::Uart1)).unwrap();
        assert_eq!(body, vec![CMD_CHIP_ERASE_ISP, STATUS_CMD_TOUT]);

        // LOAD_ADDRESS with bit 31 set (> 128 KB): byte address 0x20000 (word address 0x10000)
        let word_addr: u32 = 0x8001_0000;
        let wb = word_addr.to_be_bytes();
        let load = build_stk500v2_frame(3, &[CMD_LOAD_ADDRESS, wb[0], wb[1], wb[2], wb[3]]);
        let o = boot.feed_bytes(BootPort::Uart1, &load, &mut mem, &faults);
        let (_, body, _, _) = parse_stk500v2_frame(&tx_for(&o, BootPort::Uart1)).unwrap();
        assert_eq!(body, vec![CMD_LOAD_ADDRESS, STATUS_CMD_OK]);

        // 256-byte PROGRAM_FLASH_ISP at 0x20000
        let mut prog = vec![CMD_PROGRAM_FLASH_ISP, 0x01, 0x00, 0, 0, 0, 0, 0, 0, 0];
        prog.extend((0u8..=255u8).collect::<Vec<u8>>());
        let prog_frame = build_stk500v2_frame(4, &prog);
        let o = boot.feed_bytes(BootPort::Uart1, &prog_frame, &mut mem, &faults);
        let (_, body, _, _) = parse_stk500v2_frame(&tx_for(&o, BootPort::Uart1)).unwrap();
        assert_eq!(body, vec![CMD_PROGRAM_FLASH_ISP, STATUS_CMD_OK]);

        // Read-back at 0x20000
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

        // LEAVE_PROGMODE_ISP quirk on UART1: echo msg_buf[1] = 0x01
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

        // UART0 lock with SIGN_ON
        let o = boot.feed_bytes(
            BootPort::Uart0,
            &build_stk500v2_frame(1, &[CMD_SIGN_ON]),
            &mut mem,
            &faults,
        );
        assert_eq!(boot.active_port(), Some(BootPort::Uart0));
        assert!(boot.leds().white);
        assert!(!tx_for(&o, BootPort::Uart0).is_empty());

        // 0xC9 beacon on incomplete frame (after a lone 0x1B)
        let _ = boot.feed_bytes(BootPort::Uart0, &[MESSAGE_START], &mut mem, &faults);
        let o = boot.tick(Duration::from_millis(25), &mut mem, &faults);
        assert_eq!(
            tx_for(&o, BootPort::Uart0),
            vec![0x1B, 0x01, 0x00, 0x01, 0x0E, 0xC9, 0xDC]
        );

        // Start OTA streaming via CMD_PROGRAM_FLASH_ISP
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

        // Page 0 with wrong XOR -> status 0x01
        let mut bad_xor = build_uart0_ota_packet(0, &[0x42u8; 256]);
        bad_xor[258] ^= 0x01;
        let o = boot.feed_bytes(BootPort::Uart0, &bad_xor, &mut mem, &faults);
        assert_eq!(tx_for(&o, BootPort::Uart0), vec![0x00, 0x00, 0x01, 0x01]);

        // Page 1 instead of 0 -> status 0x02
        let bad_seq = build_uart0_ota_packet(1, &[0x42u8; 256]);
        let o = boot.feed_bytes(BootPort::Uart0, &bad_seq, &mut mem, &faults);
        assert_eq!(tx_for(&o, BootPort::Uart0), vec![0x00, 0x00, 0x02, 0x02]);

        // Valid page 0 -> status 0x00
        let page0 = build_uart0_ota_packet(0, &[0xA5u8; 256]);
        let o = boot.feed_bytes(BootPort::Uart0, &page0, &mut mem, &faults);
        assert_eq!(tx_for(&o, BootPort::Uart0), vec![0x00, 0x00, 0x00, 0x00]);
        assert_eq!(mem.read_flash(0, 4), vec![0xA5; 4]);

        // EOF frame (256 x 0xFF) -> status 0xFF, back to STK500v2
        let eof = build_uart0_ota_eof_packet(1);
        let o = boot.feed_bytes(BootPort::Uart0, &eof, &mut mem, &faults);
        assert_eq!(tx_for(&o, BootPort::Uart0), vec![0x00, 0x01, 0xFF, 0xFE]);
        assert!(!boot.is_ota_streaming());

        // LEAVE_PROGMODE_ISP on UART0
        let leave = build_stk500v2_frame(3, &[CMD_LEAVE_PROGMODE_ISP, 0x01, 0x01]);
        let o = boot.feed_bytes(BootPort::Uart0, &leave, &mut mem, &faults);
        assert!(o.exited_to_app);
        let tx = tx_for(&o, BootPort::Uart0);
        assert!(tx.starts_with(&[0x1B, 0x03, 0x00, 0x01, 0x0E, 0x11, 0x00, 0x05 ^ 0x03]));

        // Mains loss during OTA streaming -> full erase + wait for mains to return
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

        // Random ASCII traffic at wake-up on UART0: waits for 1 byte then forces exit
        let o1 = boot.feed_bytes(BootPort::Uart0, b"A", &mut mem, &faults);
        assert!(!o1.exited_to_app);
        let o2 = boot.feed_bytes(BootPort::Uart0, b"B", &mut mem, &faults);
        assert!(o2.exited_to_app);
        assert!(o2.leds.red);
        assert!(!o2.leds.white);
        // Emits fixed LEAVE ACK followed by empty STK500v2 frame (msg_len = 0 -> 1B 00 00 00 0E 15)
        assert_eq!(
            tx_for(&o2, BootPort::Uart0),
            vec![
                0x1B, 0x00, 0x00, 0x01, 0x0E, 0x11, 0x00, 0x05, // fixed 0x11 ACK
                0x1B, 0x00, 0x00, 0x00, 0x0E,
                0x15, // empty STK500v2 reply (0x3EF68 -> 0x3EEE4)
            ]
        );
    }

    #[test]
    fn uart0_preserves_first_uart0_byte_and_sets_seq_2_after_ota_eof() {
        let mut mem = SimMemory::new();
        let faults = FaultConfig::default();
        let mut boot = BootloaderEngine::new(true, BootTiming::fast_for_tests());

        let _ = boot.feed_bytes(
            BootPort::Uart0,
            &build_stk500v2_frame(1, &[CMD_PROGRAM_FLASH_ISP, 0, 0, 0]),
            &mut mem,
            &faults,
        );
        let eof = build_uart0_ota_eof_packet(0);
        let o = boot.feed_bytes(BootPort::Uart0, &eof, &mut mem, &faults);
        assert_eq!(tx_for(&o, BootPort::Uart0), vec![0x00, 0x00, 0xFF, 0xFF]);
        assert!(boot.first_uart0_byte);

        // Non-STK, non-0x01 traffic after OTA EOF still triggers fast exit with seq_num == 2
        let o1 = boot.feed_bytes(BootPort::Uart0, b"X", &mut mem, &faults);
        assert!(!o1.exited_to_app);
        let o2 = boot.feed_bytes(BootPort::Uart0, b"Y", &mut mem, &faults);
        assert!(o2.exited_to_app);
        assert_eq!(
            tx_for(&o2, BootPort::Uart0),
            vec![
                0x1B,
                0x02,
                0x00,
                0x01,
                0x0E,
                0x11,
                0x00,
                0x05 ^ 0x02,
                0x1B,
                0x02,
                0x00,
                0x00,
                0x0E,
                0x15 ^ 0x02,
            ]
        );
    }

    #[test]
    fn uart1_short_program_frames_do_not_panic() {
        let mut mem = SimMemory::new();
        let faults = FaultConfig::default();
        let mut boot = BootloaderEngine::new(true, BootTiming::fast_for_tests());

        // Lock onto UART1
        let _ = boot.feed_bytes(BootPort::Uart1, &[0x00], &mut mem, &faults);

        // Short CMD_PROGRAM_FLASH_ISP (< 10 bytes) with even num_bytes=2 must not panic
        let short_flash = build_stk500v2_frame(1, &[CMD_PROGRAM_FLASH_ISP, 0x00, 0x02, 0x00]);
        let o = boot.feed_bytes(BootPort::Uart1, &short_flash, &mut mem, &faults);
        let (_, body, ok, _) = parse_stk500v2_frame(&tx_for(&o, BootPort::Uart1)).unwrap();
        assert!(ok);
        assert_eq!(body, vec![CMD_PROGRAM_FLASH_ISP, STATUS_CMD_OK]);

        // Short CMD_PROGRAM_EEPROM_ISP (< 10 bytes) with num_bytes=0 returns OK without panic
        let short_ee = build_stk500v2_frame(2, &[CMD_PROGRAM_EEPROM_ISP, 0x00, 0x00]);
        let o = boot.feed_bytes(BootPort::Uart1, &short_ee, &mut mem, &faults);
        let (_, body, ok, _) = parse_stk500v2_frame(&tx_for(&o, BootPort::Uart1)).unwrap();
        assert!(ok);
        assert_eq!(body, vec![CMD_PROGRAM_EEPROM_ISP, STATUS_CMD_OK]);
    }

    #[test]
    fn low_level_avr_and_stk500v2_quirks() {
        let mut mem = SimMemory::new();
        let faults = FaultConfig::default();
        let mut boot = BootloaderEngine::new(true, BootTiming::fast_for_tests());
        let _ = boot.feed_bytes(BootPort::Uart1, &[0x00], &mut mem, &faults);

        // 1. msg_len == 0 frame is rejected (matches 0x3E552..0x3E568)
        let zero_len = build_stk500v2_frame(1, &[]);
        let o = boot.feed_bytes(BootPort::Uart1, &zero_len, &mut mem, &faults);
        assert!(tx_for(&o, BootPort::Uart1).is_empty());

        // 2. num_bytes == 0 or odd on Flash write/read & EEPROM read are rejected (no wrap hang)
        for frame_body in [
            vec![CMD_PROGRAM_FLASH_ISP, 0x00, 0x00, 0, 0, 0, 0, 0, 0, 0],
            vec![CMD_PROGRAM_FLASH_ISP, 0x00, 0x01, 0, 0, 0, 0, 0, 0, 0, 0xAA],
            vec![CMD_READ_FLASH_ISP, 0x00, 0x00, 0x20],
            vec![CMD_READ_FLASH_ISP, 0x00, 0x01, 0x20],
            vec![CMD_READ_EEPROM_ISP, 0x00, 0x00, 0x20],
        ] {
            let o = boot.feed_bytes(
                BootPort::Uart1,
                &build_stk500v2_frame(2, &frame_body),
                &mut mem,
                &faults,
            );
            assert!(tx_for(&o, BootPort::Uart1).is_empty());
        }

        // 3. CMD_PROGRAM_LOCK_ISP has NOR semantics (cannot set 0 bits back to 1)
        assert_eq!(mem.lock_bits, 0xCF);
        let prog_lock_clear = build_stk500v2_frame(3, &[CMD_PROGRAM_LOCK_ISP, 0, 0, 0, 0x03]);
        let _ = boot.feed_bytes(BootPort::Uart1, &prog_lock_clear, &mut mem, &faults);
        assert_eq!(mem.lock_bits, 0xC3);
        let prog_lock_try_set = build_stk500v2_frame(4, &[CMD_PROGRAM_LOCK_ISP, 0, 0, 0, 0xFF]);
        let _ = boot.feed_bytes(BootPort::Uart1, &prog_lock_try_set, &mut mem, &faults);
        assert_eq!(mem.lock_bits, 0xC3);

        // 4. Default bootloader stub encodes JMP 0x3E12C (0x0D 0x94 0x96 0xF0)
        assert_eq!(
            mem.read_flash(crate::memory::BOOTLOADER_OFFSET, 4),
            vec![0x0D, 0x94, 0x96, 0xF0]
        );
    }

    #[test]
    fn uart0_ota_eof_ff_tracker_wraps_back_to_nonzero_on_257th_ff() {
        let mut mem = SimMemory::new();
        let faults = FaultConfig::default();

        // Case A: page 255 (0x00, 0xFF) -> 257 consecutive 0xFF bytes (pkt[1..258]) + xor 0xFF
        let mut boot = BootloaderEngine::new(true, BootTiming::fast_for_tests());
        let _ = boot.feed_bytes(
            BootPort::Uart0,
            &build_stk500v2_frame(1, &[CMD_PROGRAM_FLASH_ISP, 0, 0, 0]),
            &mut mem,
            &faults,
        );
        boot.ota_state.expected_page = 255;
        let eof_255 = build_uart0_ota_eof_packet(255);
        let o = boot.feed_bytes(BootPort::Uart0, &eof_255, &mut mem, &faults);
        assert_eq!(tx_for(&o, BootPort::Uart0), vec![0x00, 0xFF, 0x00, 0xFF]);
        assert!(boot.is_ota_streaming());

        // Case B: page 510 (0x01, 0xFE) -> 256 0xFF bytes + xor = 0xFF (257th consecutive 0xFF)
        let mut boot2 = BootloaderEngine::new(true, BootTiming::fast_for_tests());
        let _ = boot2.feed_bytes(
            BootPort::Uart0,
            &build_stk500v2_frame(1, &[CMD_PROGRAM_FLASH_ISP, 0, 0, 0]),
            &mut mem,
            &faults,
        );
        boot2.ota_state.expected_page = 510;
        let eof_510 = build_uart0_ota_eof_packet(510);
        let o = boot2.feed_bytes(BootPort::Uart0, &eof_510, &mut mem, &faults);
        assert_eq!(tx_for(&o, BootPort::Uart0), vec![0x01, 0xFE, 0x00, 0xFE]);
        assert!(boot2.is_ota_streaming());
    }

    #[test]
    fn stk500v2_rejects_frames_and_reads_exceeding_msg_buf_capacity() {
        let mut mem = SimMemory::new();
        let faults = FaultConfig::default();
        let mut boot = BootloaderEngine::new(true, BootTiming::fast_for_tests());

        // Lock onto UART1
        let _ = boot.feed_bytes(BootPort::Uart1, &[0x00], &mut mem, &faults);

        // Oversized incoming frame (286 bytes > STK_MSG_BUF_CAPACITY=285) must be dropped
        let oversized_body = vec![CMD_PROGRAM_FLASH_ISP; STK_MSG_BUF_CAPACITY + 1];
        let o = boot.feed_bytes(
            BootPort::Uart1,
            &build_stk500v2_frame(1, &oversized_body),
            &mut mem,
            &faults,
        );
        assert!(tx_for(&o, BootPort::Uart1).is_empty());

        // Oversized read request (283 + 3 = 286 > 285) must be rejected (no reply)
        let read_too_big = build_stk500v2_frame(2, &[CMD_READ_EEPROM_ISP, 0x01, 0x1B, 0x20]);
        let o = boot.feed_bytes(BootPort::Uart1, &read_too_big, &mut mem, &faults);
        assert!(tx_for(&o, BootPort::Uart1).is_empty());

        // Maximum safe read (282 + 3 = 285 == STK_MSG_BUF_CAPACITY) must succeed
        let read_max = build_stk500v2_frame(3, &[CMD_READ_EEPROM_ISP, 0x01, 0x1A, 0x20]);
        let o = boot.feed_bytes(BootPort::Uart1, &read_max, &mut mem, &faults);
        let (_, body, ok, _) = parse_stk500v2_frame(&tx_for(&o, BootPort::Uart1)).unwrap();
        assert!(ok);
        assert_eq!(body.len(), STK_MSG_BUF_CAPACITY);
    }

    #[test]
    fn uart0_ota_mains_absent_before_loop_aborts_back_to_stk500v2() {
        let mut mem = SimMemory::new();
        mem.load_app_bytes(&[0x0C, 0x94, 0x00, 0x01]).unwrap();
        let faults = FaultConfig::default();
        let mut boot = BootloaderEngine::new(false, BootTiming::fast_for_tests());

        let o = boot.feed_bytes(
            BootPort::Uart0,
            &build_stk500v2_frame(1, &[CMD_PROGRAM_FLASH_ISP, 0, 0, 0]),
            &mut mem,
            &faults,
        );
        let tx = tx_for(&o, BootPort::Uart0);
        assert_eq!(
            tx,
            vec![
                0x1B, 0x01, 0x00, 0x02, 0x0E, 0x13, 0x00, 0x05, // initial OTA ACK
                0x1B, 0x02, 0x00, 0x02, 0x0E, 0x13, 0x00, 0x06, // immediate abort (0x3EEDA)
            ]
        );
        assert!(!boot.is_ota_streaming());
        assert!(!boot.is_waiting_mains_restore());
        assert!(!mem.has_valid_reset_vector());
    }

    #[test]
    fn uart0_ota_writes_into_0x3c000_gap_while_protecting_bootloader() {
        let mut mem = SimMemory::new();
        let boot_sha_before = mem.bootloader_sha256_hex();
        let faults = FaultConfig::default();
        let mut boot = BootloaderEngine::new(true, BootTiming::fast_for_tests());

        let _ = boot.feed_bytes(
            BootPort::Uart0,
            &build_stk500v2_frame(1, &[CMD_PROGRAM_FLASH_ISP, 0, 0, 0]),
            &mut mem,
            &faults,
        );

        // Simulate streaming at page 960 (0x3C000): bootloader.c has no < 0x3C000 write guard
        boot.ota_state.expected_page = 960;
        boot.ota_state.stream_addr = APP_FLASH_LIMIT;
        let pkt_960 = build_uart0_ota_packet(960, &[0x42u8; 256]);
        let o = boot.feed_bytes(BootPort::Uart0, &pkt_960, &mut mem, &faults);
        assert_eq!(tx_for(&o, BootPort::Uart0), vec![0x03, 0xC0, 0x00, 0xC0]);
        assert_eq!(mem.read_flash(APP_FLASH_LIMIT, 4), vec![0x42; 4]);

        // Bootloader region >= 0x3E000 must remain protected
        boot.ota_state.expected_page = 992;
        boot.ota_state.stream_addr = crate::memory::BOOTLOADER_OFFSET;
        let pkt_992 = build_uart0_ota_packet(992, &[0x00u8; 256]);
        let _ = boot.feed_bytes(BootPort::Uart0, &pkt_992, &mut mem, &faults);
        assert_eq!(mem.bootloader_sha256_hex(), boot_sha_before);
    }

    #[test]
    fn realistic_boot_timing_matches_bootloader_cycle_counts() {
        let t = BootTiming::realistic();
        assert_eq!(t.boot_window, Duration::from_millis(5001));
        assert_eq!(t.uart0_beacon_idle, Duration::from_micros(12_500));
        assert_eq!(t.uart0_ota_rx_timeout, Duration::from_millis(2875));
    }
}
