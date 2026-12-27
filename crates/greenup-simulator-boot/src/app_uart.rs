use std::time::Duration;

use crate::faults::FaultConfig;
use crate::memory::{SimMemory, sha256_hex};
use crate::stk500v2::BootPort;

/// Hardware and software identity of a simulated Green'up Premium power board.
#[derive(Debug, Clone)]
pub struct BoardIdentity {
    pub hardware_version: String,
    pub serial_number: String,
    pub reference: String,
    pub week_year_production: String,
    pub initial_state: char,
    pub error_code: String,
    pub dip_switches: [bool; 4],
    pub side: char,
}

impl Default for BoardIdentity {
    fn default() -> Self {
        Self {
            hardware_version: "V02.01.01".to_string(),
            serial_number: "123456".to_string(),
            reference: "058001".to_string(),
            week_year_production: "12W23".to_string(),
            initial_state: 'A',
            error_code: "0000".to_string(),
            dip_switches: [false, true, false, false],
            side: '1',
        }
    }
}

/// Firmware profile detected in Flash at the application jump (`0x0000`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FirmwareProfile {
    pub software_version: String,
    pub about: Option<String>,
    pub is_custom: bool,
}

/// SHA-256 catalog entry allowing the simulator to recognize a flashed firmware.
#[derive(Debug, Clone)]
pub struct KnownFirmwareEntry {
    pub size: usize,
    pub sha256: String,
    pub profile: FirmwareProfile,
}

/// Returns the table of known official/custom firmwares (aligned with `greenup-flash/src/whitelist.rs`).
pub fn builtin_firmware_catalog() -> Vec<KnownFirmwareEntry> {
    vec![
        KnownFirmwareEntry {
            size: 145_388,
            sha256: "6b1078e89bd9b99098b5e5114c090b6e87f39345dd628947151e4409a4782c8a".into(),
            profile: FirmwareProfile {
                software_version: "V01.03.20".into(),
                about: None,
                is_custom: false,
            },
        },
        KnownFirmwareEntry {
            size: 144_446,
            sha256: "022fd9bee8dd8281af8b8badc48da73e51f72653c4bcc8840474f1a84ac5bc1e".into(),
            profile: FirmwareProfile {
                software_version: "V01.03.50".into(),
                about: None,
                is_custom: false,
            },
        },
        KnownFirmwareEntry {
            size: 144_650,
            sha256: "e89dc0655722106cc91389e8e7b3c0ff038e2ad423d74fbb7895ecfcf9a59214".into(),
            profile: FirmwareProfile {
                software_version: "V01.16.75".into(),
                about: None,
                is_custom: false,
            },
        },
        KnownFirmwareEntry {
            size: 146_028,
            sha256: "d46a6bd65804804a0783ae166b05f906705cf26e2cc84edbc96c6c760a5e04af".into(),
            profile: FirmwareProfile {
                software_version: "V01.17.77".into(),
                about: None,
                is_custom: false,
            },
        },
        KnownFirmwareEntry {
            size: 146_414,
            sha256: "27f5f5092912c4c205dd96fbb493a8c70f92ff87cf481c9cb48ba092b7eb86fd".into(),
            profile: FirmwareProfile {
                software_version: "V01.18.04".into(),
                about: None,
                is_custom: false,
            },
        },
        KnownFirmwareEntry {
            size: 149_696,
            sha256: "94a3aa47be855ef9c832c6fc4e43e124b1c7c8a39f0c641a00b0fa402673a04b".into(),
            profile: FirmwareProfile {
                software_version: "V01.18.10".into(),
                about: None,
                is_custom: false,
            },
        },
        KnownFirmwareEntry {
            size: 147_602,
            sha256: "830209a58f51c6e92db305cf4c8b3eb00d0e155b3d95c208623a29b8e62d65bd".into(),
            profile: FirmwareProfile {
                software_version: "V01.19.02".into(),
                about: None,
                is_custom: false,
            },
        },
        KnownFirmwareEntry {
            size: 152_654,
            sha256: "03cafa3a5f2fb05f1997f8afc49525f0c010f6e2c4163e18538b3323b3c43941".into(),
            profile: FirmwareProfile {
                software_version: "V00.11.90".into(),
                about: Some(
                    "Custom FW patch V00.11.90 (based on official V01.19.02) | Author: BolzaW | https://github.com/BolzaW/greenup-flash"
                        .into(),
                ),
                is_custom: true,
            },
        },
        KnownFirmwareEntry {
            size: 152_654,
            sha256: "fd6437f8345b1d93c4ad018266a44d91210d92c77624409e5dfc016137652037".into(),
            profile: FirmwareProfile {
                software_version: "V00.11.91".into(),
                about: Some(
                    "Custom FW patch V00.11.91 (based on official V01.19.02) | Author: BolzaW | https://github.com/BolzaW/greenup-flash"
                        .into(),
                ),
                is_custom: true,
            },
        },
        KnownFirmwareEntry {
            size: 152_980,
            sha256: "fcde2b63439742500a917b8a5926564d2e1db881069a180d9b1002c70c9223bd".into(),
            profile: FirmwareProfile {
                software_version: "V00.11.92".into(),
                about: Some(
                    "Custom FW patch V00.11.92 (based on official V01.19.02) | Author: BolzaW | https://github.com/BolzaW/greenup-flash"
                        .into(),
                ),
                is_custom: true,
            },
        },
    ]
}

/// Identifies the firmware profile present in `mem` via the SHA-256 catalog or embedded markers.
pub fn identify_firmware_in_flash(
    mem: &SimMemory,
    catalog: &[KnownFirmwareEntry],
    fallback: &FirmwareProfile,
) -> FirmwareProfile {
    let trimmed = mem.trimmed_app_bytes();
    for entry in catalog {
        if trimmed.len() >= entry.size && sha256_hex(&trimmed[..entry.size]) == entry.sha256 {
            return entry.profile.clone();
        }
    }

    // Fallback: detection of an About:Custom FW ... string in Flash (useful for synthetic firmwares)
    if let Some(about_str) = extract_about_marker(trimmed) {
        let ver = extract_version_from_about(&about_str)
            .unwrap_or_else(|| fallback.software_version.clone());
        return FirmwareProfile {
            software_version: ver,
            about: Some(about_str),
            is_custom: true,
        };
    }

    fallback.clone()
}

fn extract_about_marker(bytes: &[u8]) -> Option<String> {
    let needle = b"About:Custom FW";
    let pos = bytes.windows(needle.len()).position(|w| w == needle)?;
    let slice = &bytes[pos + b"About:".len()..];
    let end = slice
        .iter()
        .position(|&b| b == 0 || b == b'\r' || b == b'\n')
        .unwrap_or_else(|| slice.len().min(160));
    String::from_utf8(slice[..end].to_vec()).ok()
}

fn extract_version_from_about(about: &str) -> Option<String> {
    let idx = about.find('V')?;
    let candidate = about.get(idx..idx + 9)?;
    let b = candidate.as_bytes();
    if b[0] == b'V'
        && b[1].is_ascii_digit()
        && b[2].is_ascii_digit()
        && b[3] == b'.'
        && b[4].is_ascii_digit()
        && b[5].is_ascii_digit()
        && b[6] == b'.'
        && b[7].is_ascii_digit()
        && b[8].is_ascii_digit()
    {
        Some(candidate.to_string())
    } else {
        None
    }
}

/// Computes the Modbus CRC-16 (`init = 0xFFFF`, reflected polynomial `0xA001`) over `data`.
pub fn crc16_modbus(data: &[u8]) -> u16 {
    let mut crc: u16 = 0xFFFF;
    for &b in data {
        crc ^= u16::from(b);
        for _ in 0..8 {
            if (crc & 1) != 0 {
                crc = (crc >> 1) ^ 0xA001;
            } else {
                crc >>= 1;
            }
        }
    }
    crc
}

/// Computes the exact 28-byte `UpdateAuth:` code as implemented by the ATmega2560 firmware
/// (`supervisor_commands.cpp` + `crc16Modbus(..., 27)` with inclusive loop `0..=27`).
pub fn compute_update_auth_28(identity: &BoardIdentity, sw_version: &str) -> u16 {
    let sw = normalize_version(sw_version);
    let hw = normalize_version(&identity.hardware_version);
    let prod = identity.week_year_production.trim().as_bytes();
    let sn = identity.serial_number.trim().as_bytes();
    let rf = identity.reference.trim().as_bytes();
    let sw_b = sw.as_bytes();
    let hw_b = hw.as_bytes();

    if prod.len() < 5 || sw_b.len() < 9 || hw_b.len() < 9 || sn.len() < 6 || rf.len() < 6 {
        return 0;
    }

    let key: [u8; 28] = [
        prod[0], sw_b[8], sn[2], hw_b[8], rf[1], prod[4], sw_b[1], sn[1], hw_b[7], rf[3], prod[1],
        sw_b[4], sn[5], hw_b[1], rf[4], prod[3], sw_b[2], sn[0], hw_b[2], rf[5], sw_b[5], sn[4],
        hw_b[4], rf[2], sw_b[7], sn[3], hw_b[5], rf[0],
    ];
    crc16_modbus(&key)
}

fn normalize_version(v: &str) -> String {
    let cleaned: String = v
        .trim()
        .chars()
        .filter(|&c| c != ':' && !c.is_whitespace())
        .collect();
    if cleaned.starts_with('V') {
        cleaned
    } else if cleaned.contains('.') {
        format!("V{cleaned}")
    } else if cleaned.len() == 6 && cleaned.chars().all(|c| c.is_ascii_digit()) {
        format!("V{}.{}.{}", &cleaned[0..2], &cleaned[2..4], &cleaned[4..6])
    } else {
        format!("V{cleaned}")
    }
}

fn compact_6_digits(v: &str) -> [u8; 6] {
    let digits: Vec<u8> = v.bytes().filter(|b| b.is_ascii_digit()).take(6).collect();
    let mut out = [b'0'; 6];
    for (i, &d) in digits.iter().enumerate() {
        out[i] = d;
    }
    out
}

/// Result of an application interaction on `UART0` or `UART1`.
#[derive(Debug, Clone, Default)]
pub struct AppStepOutcome {
    pub uart0_tx: Vec<u8>,
    pub uart1_tx: Vec<u8>,
    /// Transition to `WatchdogCountdown` triggered by `0x1B` on `UART1`.
    pub trigger_wdt_reboot: bool,
    /// Immediate jump to `0x3C000` triggered by BLE FC 04 register 35 on `UART0`.
    pub trigger_direct_bootloader_jmp: bool,
}

/// Inactivity timeout terminating a `Serial1` command line without `\r` (`serial1_commands.cpp:351`).
pub const UART1_LINE_TIMEOUT: Duration = Duration::from_millis(20);
/// Inter-byte timeout discarding an incomplete BLE frame on `UART0` (`main_processing.cpp:310`).
pub const UART0_BLE_FRAME_TIMEOUT: Duration = Duration::from_millis(101);

/// Application firmware state machine on `UART1` (ASCII supervisor) and `UART0` (binary BLE module).
#[derive(Debug, Clone)]
pub struct AppUartState {
    pub identity: BoardIdentity,
    pub firmware: FirmwareProfile,
    pub state: char,
    pub error_code: String,
    pub kit_com: bool,
    pub initialized_pending: bool,
    pub esc_lockout_armed: bool,
    uart1_line_buf: Vec<u8>,
    uart1_idle: Duration,
    uart0_frame_buf: Vec<u8>,
    uart0_idle: Duration,
}

impl AppUartState {
    pub fn new(identity: BoardIdentity, firmware: FirmwareProfile) -> Self {
        let initial_state = identity.initial_state;
        let error_code = identity.error_code.clone();
        Self {
            identity,
            firmware,
            state: initial_state,
            error_code,
            kit_com: false,
            initialized_pending: true,
            esc_lockout_armed: false,
            uart1_line_buf: Vec::with_capacity(128),
            uart1_idle: Duration::ZERO,
            uart0_frame_buf: Vec::with_capacity(64),
            uart0_idle: Duration::ZERO,
        }
    }

    /// Advances application-layer inter-byte timeouts (`UART1` 20 ms line, `UART0` 101 ms BLE frame).
    pub fn tick(&mut self, dt: Duration, faults: &FaultConfig) -> AppStepOutcome {
        let mut out = AppStepOutcome::default();
        if !self.uart1_line_buf.is_empty() {
            self.uart1_idle += dt;
            if self.uart1_idle >= UART1_LINE_TIMEOUT {
                let line = String::from_utf8_lossy(&self.uart1_line_buf).to_string();
                self.uart1_line_buf.clear();
                self.uart1_idle = Duration::ZERO;
                let replies = self.handle_uart1_command(line.trim(), faults);
                for r in replies {
                    out.uart1_tx.extend_from_slice(r.as_bytes());
                    out.uart1_tx.extend_from_slice(b"\r\n");
                }
            }
        }
        if !self.uart0_frame_buf.is_empty() {
            self.uart0_idle += dt;
            if self.uart0_idle >= UART0_BLE_FRAME_TIMEOUT {
                self.uart0_frame_buf.clear();
                self.uart0_idle = Duration::ZERO;
            }
        }
        out
    }

    pub fn feed_bytes(
        &mut self,
        port: BootPort,
        bytes: &[u8],
        faults: &FaultConfig,
    ) -> AppStepOutcome {
        match port {
            BootPort::Uart1 => self.feed_uart1_bytes(bytes, faults),
            BootPort::Uart0 => self.feed_uart0_bytes(bytes, faults),
        }
    }

    fn feed_uart1_bytes(&mut self, bytes: &[u8], faults: &FaultConfig) -> AppStepOutcome {
        let mut out = AppStepOutcome::default();

        for &b in bytes {
            // Immediate ESC (0x1B) detection without waiting for '\r' (see serial1_commands.cpp:342)
            if b == 0x1B && self.kit_com && self.esc_lockout_armed && !faults.ignore_esc_reboot {
                self.uart1_line_buf.clear();
                out.trigger_wdt_reboot = true;
                return out;
            }

            if b == b'\r' {
                self.uart1_idle = Duration::ZERO;
                if !self.uart1_line_buf.is_empty() {
                    let line = String::from_utf8_lossy(&self.uart1_line_buf).to_string();
                    self.uart1_line_buf.clear();
                    let replies = self.handle_uart1_command(line.trim(), faults);
                    for r in replies {
                        out.uart1_tx.extend_from_slice(r.as_bytes());
                        out.uart1_tx.extend_from_slice(b"\r\n");
                    }
                }
            } else if self.uart1_line_buf.len() < 250 {
                self.uart1_line_buf.push(b);
                self.uart1_idle = Duration::ZERO;
            }
        }

        out
    }

    fn handle_uart1_command(&mut self, cmd: &str, faults: &FaultConfig) -> Vec<String> {
        if cmd.is_empty() {
            return vec![];
        }

        if !self.kit_com {
            if cmd.starts_with("RaspberryPiModeOK") {
                self.kit_com = true;
                let mut out = Vec::with_capacity(5);
                for (idx, &dip) in self.identity.dip_switches.iter().enumerate() {
                    out.push(format!("DIP{}:{}", idx + 1, if dip { 1 } else { 0 }));
                }
                out.push(format!(
                    "Initialized:{}",
                    if self.initialized_pending { 1 } else { 0 }
                ));
                self.initialized_pending = false;
                return out;
            }
            if cmd.starts_with("RaspberryPiMode?") {
                return vec![format!(
                    "RaspberryPiMode:{}",
                    if self.kit_com { 1 } else { 0 }
                )];
            }
            return vec![];
        }

        if cmd == "ping" {
            return vec!["pong".to_string()];
        }

        // Faithful to `supervisor_commands.cpp:564-575`: repeated RaspberryPiModeOK
        // replies with `Side:<uint8>` (`49` for `'1'`) followed by `DIP1..4` (without `Initialized:`).
        if cmd.starts_with("RaspberryPiModeOK") {
            let mut out = Vec::with_capacity(5);
            out.push(format!("Side:{}", self.identity.side as u8));
            for (idx, &dip) in self.identity.dip_switches.iter().enumerate() {
                out.push(format!("DIP{}:{}", idx + 1, if dip { 1 } else { 0 }));
            }
            return out;
        }

        if let Some(arg) = cmd.strip_prefix("UpdateAuth:") {
            let trimmed = arg.trim();
            if faults.reject_update_auth {
                self.esc_lockout_armed = false;
                return vec!["UpdateCodeNOK".to_string()];
            }
            let is_5_digits = trimmed.len() == 5 && trimmed.bytes().all(|b| b.is_ascii_digit());
            if self.firmware.is_custom && is_5_digits {
                self.esc_lockout_armed = true;
                return vec!["UpdateCodeOK".to_string()];
            }
            let expected = compute_update_auth_28(&self.identity, &self.firmware.software_version);
            let supplied = trimmed.parse::<u16>().unwrap_or(u16::MAX);
            if supplied == expected {
                self.esc_lockout_armed = true;
                return vec!["UpdateCodeOK".to_string()];
            } else {
                self.esc_lockout_armed = false;
                return vec!["UpdateCodeNOK".to_string()];
            }
        }

        if let Some(q) = cmd.strip_suffix('?') {
            return match q {
                "SoftwareVersion" => {
                    vec![format!(
                        "SoftwareVersion:{}",
                        normalize_version(&self.firmware.software_version)
                    )]
                }
                "HardwareVersion" => {
                    vec![format!(
                        "HardwareVersion:{}",
                        normalize_version(&self.identity.hardware_version)
                    )]
                }
                "SerialNumber" => {
                    vec![format!("SerialNumber:{}", self.identity.serial_number)]
                }
                "Reference" => vec![format!("Reference:{}", self.identity.reference)],
                "WeekYearProduction" => vec![format!(
                    "WeekYearProduction:{}",
                    self.identity.week_year_production
                )],
                "State" => vec![format!("State:{}", self.state)],
                "E" => vec![format!("E:{}", self.error_code)],
                "KitCom" => vec![format!("KitCom:{}", if self.kit_com { 1 } else { 0 })],
                "About" => match &self.firmware.about {
                    Some(info) => vec![format!("About:{info}")],
                    None => vec!["Default:About?".to_string()],
                },
                // Faithful to `supervisor_commands.cpp:544-546`: preserves trailing '?'.
                _ => vec![format!("Default:{cmd}")],
            };
        }

        vec![format!("Default:{cmd}")]
    }

    /// Handles the binary BLE protocol on `UART0` (`main_processing.cpp:285-617`),
    /// notably register `35` triggering `asm("jmp 0x3C000");`.
    fn feed_uart0_bytes(&mut self, bytes: &[u8], faults: &FaultConfig) -> AppStepOutcome {
        let mut out = AppStepOutcome::default();

        for &b in bytes {
            if self.uart0_frame_buf.is_empty() && b != 0x01 {
                continue;
            }
            self.uart0_idle = Duration::ZERO;
            self.uart0_frame_buf.push(b);

            // BLE frame: [0x01, fc, reg, ..., 0xFF, crc_hi, crc_lo] (length >= 6)
            let len = self.uart0_frame_buf.len();
            if len >= 6 && self.uart0_frame_buf[len - 3] == 0xFF {
                let frame = std::mem::take(&mut self.uart0_frame_buf);
                self.uart0_idle = Duration::ZERO;
                let payload_len = frame.len() - 2; // includes 0xFF
                let expected_crc = crc16_modbus(&frame[..payload_len]);
                let actual_crc =
                    u16::from_be_bytes([frame[frame.len() - 2], frame[frame.len() - 1]]);
                if expected_crc == actual_crc && frame[1] == 0x04 {
                    let reg = frame[2];
                    if let Some((resp, jump_boot)) = self.handle_uart0_fc04(reg, faults) {
                        out.uart0_tx.extend_from_slice(&resp);
                        if jump_boot {
                            out.trigger_direct_bootloader_jmp = true;
                            return out;
                        }
                    }
                }
            } else if len >= 50 {
                self.uart0_frame_buf.clear();
            }
        }

        out
    }

    fn handle_uart0_fc04(&self, reg: u8, faults: &FaultConfig) -> Option<(Vec<u8>, bool)> {
        let mut out = vec![0x01u8, 0x04, reg];
        let mut jump_boot = false;

        match reg {
            1 => {
                // SerialNumber as a 24-bit big-endian integer
                let sn: u32 = self.identity.serial_number.trim().parse().unwrap_or(0);
                out.push(((sn >> 16) & 0xFF) as u8);
                out.push(((sn >> 8) & 0xFF) as u8);
                out.push((sn & 0xFF) as u8);
            }
            2 => {
                // Reference parsed as 32-bit `long`, truncated to low 16 bits BE (`main_processing.cpp:340-356`)
                let rf: u32 = self.identity.reference.trim().parse().unwrap_or(0);
                out.push(((rf >> 8) & 0xFF) as u8);
                out.push((rf & 0xFF) as u8);
            }
            3 => {
                // WeekYearProduction (ex: "12W23" -> [12, 23])
                let b = self.identity.week_year_production.as_bytes();
                let hi = (b.first().copied().unwrap_or(b'0') - b'0') * 10
                    + (b.get(1).copied().unwrap_or(b'0') - b'0');
                let lo = (b.get(3).copied().unwrap_or(b'0') - b'0') * 10
                    + (b.get(4).copied().unwrap_or(b'0') - b'0');
                out.push(hi);
                out.push(lo);
            }
            4 => {
                let d = compact_6_digits(&self.firmware.software_version);
                out.push((d[0] - b'0') * 10 + (d[1] - b'0'));
                out.push((d[2] - b'0') * 10 + (d[3] - b'0'));
                out.push((d[4] - b'0') * 10 + (d[5] - b'0'));
            }
            5 => {
                let d = compact_6_digits(&self.identity.hardware_version);
                out.push((d[0] - b'0') * 10 + (d[1] - b'0'));
                out.push((d[2] - b'0') * 10 + (d[3] - b'0'));
                out.push((d[4] - b'0') * 10 + (d[5] - b'0'));
            }
            35 => {
                if faults.uart0_refuse_jmp {
                    return None;
                }
                out.push(1);
                jump_boot = true;
            }
            _ => return None,
        }

        out.push(0xFF);
        let crc = crc16_modbus(&out);
        out.push((crc >> 8) as u8);
        out.push((crc & 0xFF) as u8);
        Some((out, jump_boot))
    }
}

/// Builds a BLE FC 04 request on `UART0` (`[0x01, 0x04, reg, 0xFF, crc_hi, crc_lo]`).
pub fn build_uart0_ble_fc04_request(reg: u8) -> Vec<u8> {
    let mut frame = vec![0x01, 0x04, reg, 0xFF];
    let crc = crc16_modbus(&frame);
    frame.push((crc >> 8) as u8);
    frame.push((crc & 0xFF) as u8);
    frame
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn update_auth_28_matches_greenup_flash_and_firmware() {
        let id = BoardIdentity {
            hardware_version: "V02.01.01".into(),
            serial_number: "123456".into(),
            reference: "058001".into(),
            week_year_production: "12W23".into(),
            ..Default::default()
        };
        let code = compute_update_auth_28(&id, "V01.18.10");
        assert_eq!(code, crc16_modbus(b"1031530200216002112185081410"));
    }

    #[test]
    fn uart1_esc_only_reboots_after_handshake_and_valid_auth() {
        let id = BoardIdentity::default();
        let fw = FirmwareProfile {
            software_version: "V01.19.02".into(),
            about: None,
            is_custom: false,
        };
        let mut app = AppUartState::new(id.clone(), fw);
        let faults = FaultConfig::default();

        // ESC before handshake/auth: ignored
        let o = app.feed_bytes(BootPort::Uart1, &[0x1B, b'\r'], &faults);
        assert!(!o.trigger_wdt_reboot);

        let o = app.feed_bytes(BootPort::Uart1, b"RaspberryPiModeOK\r", &faults);
        assert!(String::from_utf8_lossy(&o.uart1_tx).contains("Initialized:1"));

        let code = compute_update_auth_28(&id, "V01.19.02");
        let cmd = format!("UpdateAuth:{code}\r");
        let o = app.feed_bytes(BootPort::Uart1, cmd.as_bytes(), &faults);
        assert!(String::from_utf8_lossy(&o.uart1_tx).contains("UpdateCodeOK"));

        let o = app.feed_bytes(BootPort::Uart1, &[0x1B], &faults);
        assert!(o.trigger_wdt_reboot);
    }

    #[test]
    fn uart0_ble_reg35_triggers_direct_bootloader_jump() {
        let id = BoardIdentity::default();
        let fw = FirmwareProfile {
            software_version: "V01.19.02".into(),
            about: None,
            is_custom: false,
        };
        let mut app = AppUartState::new(id, fw);
        let faults = FaultConfig::default();

        let req = build_uart0_ble_fc04_request(35);
        let o = app.feed_bytes(BootPort::Uart0, &req, &faults);
        assert!(o.trigger_direct_bootloader_jmp);
        assert_eq!(o.uart0_tx.len(), 7);
        assert_eq!(&o.uart0_tx[..5], &[0x01, 0x04, 35, 1, 0xFF]);
    }

    #[test]
    fn uart1_supervisor_protocol_matches_firmware_quirks() {
        let id = BoardIdentity::default();
        let fw = FirmwareProfile {
            software_version: "V01.19.02".into(),
            about: None,
            is_custom: false,
        };
        let mut app = AppUartState::new(id, fw);
        let faults = FaultConfig::default();

        // First handshake: DIP1..4 + Initialized:1
        let o = app.feed_bytes(BootPort::Uart1, b"RaspberryPiModeOK\r", &faults);
        let resp = String::from_utf8_lossy(&o.uart1_tx);
        assert!(resp.contains("DIP2:1"));
        assert!(resp.contains("Initialized:1"));
        assert!(!resp.contains("Side:"));

        // Repeated RaspberryPiModeOK: Side:49 (uint8_t '1') + DIP1..4 (no Initialized:)
        let o = app.feed_bytes(BootPort::Uart1, b"RaspberryPiModeOK\r", &faults);
        let resp = String::from_utf8_lossy(&o.uart1_tx);
        assert!(resp.contains("Side:49"));
        assert!(resp.contains("DIP2:1"));
        assert!(!resp.contains("Initialized:"));

        // Unknown query preserves trailing '?'
        let o = app.feed_bytes(BootPort::Uart1, b"UnknownFoo?\r", &faults);
        assert_eq!(
            String::from_utf8_lossy(&o.uart1_tx),
            "Default:UnknownFoo?\r\n"
        );

        // '\n' alone does not flush immediately, but 20 ms inactivity timeout does
        let o = app.feed_bytes(BootPort::Uart1, b"ping\n", &faults);
        assert!(o.uart1_tx.is_empty());
        let o = app.tick(Duration::from_millis(20), &faults);
        assert_eq!(String::from_utf8_lossy(&o.uart1_tx), "pong\r\n");
    }

    #[test]
    fn uart0_ble_interbyte_timeout_and_reg2_32bit_truncation() {
        let id = BoardIdentity {
            reference: "068001".into(), // > 65535 -> low 16 bits = 0x09A1
            ..BoardIdentity::default()
        };
        let fw = FirmwareProfile {
            software_version: "V01.19.02".into(),
            about: None,
            is_custom: false,
        };
        let mut app = AppUartState::new(id, fw);
        let faults = FaultConfig::default();

        // Incomplete BLE frame cleared after 101 ms inter-byte timeout
        let req = build_uart0_ble_fc04_request(2);
        let _ = app.feed_bytes(BootPort::Uart0, &req[..3], &faults);
        let _ = app.tick(Duration::from_millis(101), &faults);
        // Trailing bytes of the old frame do not trigger a response
        let o = app.feed_bytes(BootPort::Uart0, &req[3..], &faults);
        assert!(o.uart0_tx.is_empty());

        // Clear any leftover CRC byte that happened to equal 0x01 before sending a fresh frame
        let _ = app.tick(Duration::from_millis(101), &faults);

        // Complete request for reg 2 returns low 16 bits of 68001 (0x09, 0xA1)
        let o = app.feed_bytes(BootPort::Uart0, &req, &faults);
        assert_eq!(&o.uart0_tx[..6], &[0x01, 0x04, 2, 0x09, 0xA1, 0xFF]);
    }
}
