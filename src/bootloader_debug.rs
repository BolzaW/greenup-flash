use std::ffi::OsString;
use std::io::{Read, Write};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use chrono::Local;
use dialoguer::console::style;
use dialoguer::theme::ColorfulTheme;
use dialoguer::{Input, Select};
use greenup_driver::ATMEGA_BAUD_RATE;
use greenup_protocol::{Command as ProtoCommand, ProtocolEvent};
use serialport::{DataBits, FlowControl, Parity, SerialPort, StopBits};

use crate::auth::compute_update_auth;
use crate::avrdude::{ATMEGA2560_PART, AvrdudeRunner, BOOTLOADER_BAUD, run_command_streaming};
use crate::commands::DEFAULT_BACKUPS_DIR;
use crate::intel_hex::{
    ATMEGA2560_BOOTLOADER_OFFSET, encode_intel_hex_at, extract_bootloader_region,
    read_intel_hex_file,
};
use crate::patch::sha256_hex;
use crate::serial_client::{BoardInfo, SerialSession, ensure_port_not_in_use};

const STK_MESSAGE_START: u8 = 0x1B;
const STK_TOKEN: u8 = 0x0E;

pub(crate) const CMD_SIGN_ON: u8 = 0x01;
const CMD_GET_PARAMETER: u8 = 0x03;
pub(crate) const CMD_LOAD_ADDRESS: u8 = 0x06;
const CMD_ENTER_PROGMODE_ISP: u8 = 0x10;
pub(crate) const CMD_LEAVE_PROGMODE_ISP: u8 = 0x11;
const CMD_READ_EEPROM_ISP: u8 = 0x16;

pub(crate) const STATUS_CMD_OK: u8 = 0x00;
/// Longueur du bloc d'identité contigu en début d'EEPROM (`0x00..=0x20`).
pub const EEPROM_IDENTITY_LEN: usize = 33;
/// Taille totale de l'EEPROM interne de l'ATmega2560 (4 Ko).
pub const ATMEGA2560_EEPROM_SIZE: u16 = 4096;
/// Taille max d'un bloc lu par trame `CMD_READ_EEPROM_ISP` (`msg_buf` bootloader = 260 octets).
const EEPROM_READ_CHUNK_MAX: usize = 128;

/// Identité de la borne décodée depuis les 33 premiers octets de l'EEPROM interne ATmega2560.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EepromBoardIdentity {
    pub reference: Option<String>,
    pub serial_number: Option<String>,
    pub software_version: Option<String>,
    pub hardware_version: Option<String>,
    pub week_year_production: Option<String>,
}

impl EepromBoardIdentity {
    /// Converts the EEPROM identity into a `BoardInfo` suitable for `firmware_trust::resolve_trust_with_board`.
    pub fn to_board_info(&self, port: &str) -> BoardInfo {
        BoardInfo {
            port: port.to_string(),
            ping_ok: false,
            software_version: self.software_version.clone(),
            about: None,
            hardware_version: self.hardware_version.clone(),
            serial_number: self.serial_number.clone(),
            reference: self.reference.clone(),
            week_year_production: self.week_year_production.clone(),
            state: None,
            error_code: None,
        }
    }
}

/// Result of catching the STK500v2 bootloader at cold start in rescue mode.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RescueBootloaderCatch {
    pub signature: String,
    pub eeprom_identity: Option<EepromBoardIdentity>,
}

/// Builds an STK500v2 (AVR068) frame with an XOR checksum.
pub fn build_stk500v2_frame(seq: u8, body: &[u8]) -> Vec<u8> {
    let len = body.len() as u16;
    let mut frame = Vec::with_capacity(6 + body.len());
    frame.push(STK_MESSAGE_START);
    frame.push(seq);
    frame.push((len >> 8) as u8);
    frame.push((len & 0xFF) as u8);
    frame.push(STK_TOKEN);
    frame.extend_from_slice(body);

    let checksum = frame.iter().fold(0u8, |acc, &b| acc ^ b);
    frame.push(checksum);
    frame
}

/// Parses a raw STK500v2 response and returns `(seq, body, checksum_ok)`.
pub fn parse_stk500v2_frame(raw: &[u8]) -> Option<(u8, Vec<u8>, bool)> {
    let start = raw.iter().position(|&b| b == STK_MESSAGE_START)?;
    let slice = &raw[start..];
    if slice.len() < 6 {
        return None;
    }
    let seq = slice[1];
    let size = u16::from_be_bytes([slice[2], slice[3]]) as usize;
    if slice[4] != STK_TOKEN {
        return None;
    }
    let total = 5 + size + 1;
    if slice.len() < total {
        return None;
    }
    let body = slice[5..5 + size].to_vec();
    let expected_cs = slice[..total - 1].iter().fold(0u8, |acc, &b| acc ^ b);
    let actual_cs = slice[total - 1];
    Some((seq, body, expected_cs == actual_cs))
}

/// Checks whether an STK500v2 frame body is a valid response to `CMD_SIGN_ON`
/// and extracts the ASCII signature (e.g. `"AVRISP_2"`).
pub fn extract_sign_on_signature(body: &[u8]) -> Option<String> {
    if body.len() < 3 || body[0] != CMD_SIGN_ON || body[1] != 0x00 {
        return None;
    }
    let sig_len = body[2] as usize;
    if body.len() < 3 + sig_len || sig_len == 0 {
        return None;
    }
    let sig: String = body[3..3 + sig_len]
        .iter()
        .map(|&b| if b.is_ascii_graphic() { b as char } else { '?' })
        .collect();
    Some(sig)
}

/// Builds the STK500v2 `CMD_LOAD_ADDRESS` body from a byte address.
///
/// The Legrand bootloader shifts the received value left by one bit (`<< 1`).
pub fn build_load_address_body(byte_addr: u32) -> [u8; 5] {
    let word_addr = (byte_addr >> 1).to_be_bytes();
    [
        CMD_LOAD_ADDRESS,
        word_addr[0],
        word_addr[1],
        word_addr[2],
        word_addr[3],
    ]
}

/// Builds the STK500v2 `CMD_READ_EEPROM_ISP` body.
pub fn build_read_eeprom_body(num_bytes: u16) -> [u8; 4] {
    let len = num_bytes.to_be_bytes();
    [CMD_READ_EEPROM_ISP, len[0], len[1], 0x20]
}

/// Validates the `CMD_READ_EEPROM_ISP` reply and returns the read bytes.
pub fn parse_read_eeprom_reply(body: &[u8], expected_len: usize) -> Option<Vec<u8>> {
    if body.len() != expected_len + 3
        || body[0] != CMD_READ_EEPROM_ISP
        || body[1] != STATUS_CMD_OK
        || body[expected_len + 2] != STATUS_CMD_OK
    {
        return None;
    }
    Some(body[2..2 + expected_len].to_vec())
}

fn parse_ascii_digits(slice: &[u8]) -> Option<String> {
    if !slice.iter().all(|b| b.is_ascii_digit()) {
        return None;
    }
    String::from_utf8(slice.to_vec()).ok()
}

fn format_version_6(digits: &str) -> String {
    format!("V{}.{}.{}", &digits[0..2], &digits[2..4], &digits[4..6])
}

/// Décode les 5 champs d'identité de la borne depuis les 33 premiers octets EEPROM (`0x00..=0x20`).
///
/// Retourne `None` si le tampon est trop court, entièrement vierge (`0xFF`) ou sans aucun champ valide.
pub fn parse_eeprom_board_identity(bytes: &[u8]) -> Option<EepromBoardIdentity> {
    if bytes.len() < EEPROM_IDENTITY_LEN {
        return None;
    }
    let slice = &bytes[..EEPROM_IDENTITY_LEN];
    if slice.iter().all(|&b| b == 0xFF) {
        return None;
    }

    let reference = parse_ascii_digits(&slice[0x00..0x06]);
    let serial_number = parse_ascii_digits(&slice[0x07..0x0D]);
    let software_version = parse_ascii_digits(&slice[0x0E..0x14]).map(|d| format_version_6(&d));
    let hardware_version = parse_ascii_digits(&slice[0x15..0x1B]).map(|d| format_version_6(&d));
    let week_year_production =
        parse_ascii_digits(&slice[0x1C..0x20]).map(|d| format!("{}W{}", &d[0..2], &d[2..4]));

    if reference.is_none()
        && serial_number.is_none()
        && software_version.is_none()
        && hardware_version.is_none()
        && week_year_production.is_none()
    {
        return None;
    }

    Some(EepromBoardIdentity {
        reference,
        serial_number,
        software_version,
        hardware_version,
        week_year_production,
    })
}

pub(crate) fn stk_exchange(
    port: &mut Box<dyn SerialPort>,
    seq: &mut u8,
    body: &[u8],
    timeout: Duration,
) -> Result<Vec<u8>> {
    let tx_seq = *seq;
    let frame = build_stk500v2_frame(tx_seq, body);
    *seq = seq.wrapping_add(1).max(1);

    let _ = port.clear(serialport::ClearBuffer::Input);
    port.write_all(&frame)?;
    port.flush()?;

    let deadline = Instant::now() + timeout;
    let mut rx = Vec::new();
    let mut chunk = [0u8; 256];
    while Instant::now() < deadline {
        match port.read(&mut chunk) {
            Ok(n) if n > 0 => {
                rx.extend_from_slice(&chunk[..n]);
                if let Some((rseq, rbody, cs_ok)) = parse_stk500v2_frame(&rx) {
                    if !cs_ok {
                        bail!(
                            "Checksum STK500v2 invalide sur la réponse (cmd 0x{:02X})",
                            body[0]
                        );
                    }
                    if rseq != tx_seq {
                        bail!(
                            "Numéro de séquence STK500v2 inattendu : reçu {rseq}, attendu {tx_seq}"
                        );
                    }
                    return Ok(rbody);
                }
            }
            Ok(_) => {}
            Err(e)
                if e.kind() == std::io::ErrorKind::TimedOut
                    || e.kind() == std::io::ErrorKind::WouldBlock => {}
            Err(e) => return Err(e.into()),
        }
    }

    bail!(
        "Timeout STK500v2 sur la commande 0x{:02X} ({} octets reçus)",
        body[0],
        rx.len()
    )
}

/// Lit `len` octets dans l'EEPROM interne via le bootloader STK500v2 actif sur `port`.
///
/// Gère le quirk de `bootloader.c` (`CMD_LOAD_ADDRESS` décale `<< 1`, alors que
/// `CMD_READ_EEPROM_ISP` utilise directement `EEAR = (uint16_t)address` sans `>> 1`).
pub fn read_eeprom_bytes(
    port: &mut Box<dyn SerialPort>,
    seq: &mut u8,
    start_addr: u16,
    len: u16,
) -> Result<Vec<u8>> {
    let total = usize::from(len);
    let mut result = Vec::with_capacity(total);
    let mut offset = 0usize;

    while offset < total {
        let cur_addr = usize::from(start_addr) + offset;
        let skip = cur_addr & 1;
        let aligned_addr = (cur_addr - skip) as u32;
        let remaining = total - offset;
        let chunk_len = remaining.min(EEPROM_READ_CHUNK_MAX - skip);
        let wire_len = (chunk_len + skip) as u16;

        let load_resp = stk_exchange(
            port,
            seq,
            &build_load_address_body(aligned_addr),
            Duration::from_millis(800),
        )?;
        if load_resp.len() < 2 || load_resp[0] != CMD_LOAD_ADDRESS || load_resp[1] != STATUS_CMD_OK
        {
            bail!(
                "CMD_LOAD_ADDRESS (0x{aligned_addr:04X}) refusé par le bootloader : {}",
                hex::encode(&load_resp)
            );
        }

        let read_resp = stk_exchange(
            port,
            seq,
            &build_read_eeprom_body(wire_len),
            Duration::from_millis(1200),
        )?;
        let Some(data) = parse_read_eeprom_reply(&read_resp, usize::from(wire_len)) else {
            bail!(
                "Réponse CMD_READ_EEPROM_ISP invalide à 0x{aligned_addr:04X} ({} octets demandés) : {}",
                wire_len,
                hex::encode(&read_resp)
            );
        };

        result.extend_from_slice(&data[skip..]);
        offset += chunk_len;
    }

    Ok(result)
}

/// Active polling at cold start: sends `CMD_SIGN_ON` every ~200 ms on `port_name`
/// to catch the STK500v2 bootloader during its 5 s boot window (UART1), then reads the
/// 33-byte identity block (`0x0000..=0x0020`) from internal EEPROM while the bootloader
/// session is already open.
///
/// Releases the serial port immediately afterwards so `avrdude` can take over.
/// If the EEPROM is blank (`0xFF`) or unreadable, `eeprom_identity` is `None` rather than an error.
pub fn catch_bootloader_and_read_identity(
    port_name: &str,
    timeout: Duration,
) -> Result<RescueBootloaderCatch> {
    ensure_port_not_in_use(port_name)?;

    let sign_on = build_stk500v2_frame(1, &[CMD_SIGN_ON]);
    let deadline = Instant::now() + timeout;
    let mut port: Option<Box<dyn SerialPort>> = None;

    while Instant::now() < deadline {
        if port.is_none() {
            match serialport::new(port_name, ATMEGA_BAUD_RATE)
                .data_bits(DataBits::Eight)
                .parity(Parity::None)
                .stop_bits(StopBits::One)
                .flow_control(FlowControl::None)
                .timeout(Duration::from_millis(80))
                .open()
            {
                Ok(p) => port = Some(p),
                Err(_) => {
                    std::thread::sleep(Duration::from_millis(150));
                    continue;
                }
            }
        }

        if let Some(p) = port.as_mut() {
            let _ = p.clear(serialport::ClearBuffer::Input);
            if p.write_all(&sign_on).and_then(|_| p.flush()).is_err() {
                port = None;
                std::thread::sleep(Duration::from_millis(150));
                continue;
            }

            let rx = read_bytes_for(p, Duration::from_millis(180));
            if let Some((_, body, true)) = parse_stk500v2_frame(&rx)
                && let Some(sig) = extract_sign_on_signature(&body)
            {
                let mut seq: u8 = 2;
                let eeprom_identity =
                    match read_eeprom_bytes(p, &mut seq, 0, EEPROM_IDENTITY_LEN as u16) {
                        Ok(bytes) => parse_eeprom_board_identity(&bytes),
                        Err(_) => None,
                    };
                drop(port);
                return Ok(RescueBootloaderCatch {
                    signature: sig,
                    eeprom_identity,
                });
            }
        }
    }

    bail!(
        "{}",
        crate::i18n::msg()
            .rescue_timeout
            .replace("{port}", port_name)
            .replace("{secs}", &timeout.as_secs().to_string())
    )
}

/// Best-effort exit from an active STK500v2 bootloader (`CMD_LEAVE_PROGMODE_ISP`),
/// used when rescue mode aborts after catching the bootloader (e.g. Level 2 hardware mismatch).
pub fn leave_bootloader_best_effort(port_name: &str) {
    if let Ok(mut port) = open_raw_serial(port_name) {
        let mut seq: u8 = 1;
        let _ = stk_exchange(
            &mut port,
            &mut seq,
            &[CMD_LEAVE_PROGMODE_ISP, 0x01, 0x01],
            Duration::from_millis(500),
        );
    }
}

/// Active polling at cold start: sends `CMD_SIGN_ON` every ~200 ms on `port_name`
/// to catch the STK500v2 bootloader during its 5 s boot window (UART1).
///
/// As soon as a valid `AVRISP_2` response is received (checksum OK), immediately releases the serial port
/// so that `avrdude` can take over.
pub fn catch_bootloader_on_boot(port_name: &str, timeout: Duration) -> Result<String> {
    catch_bootloader_and_read_identity(port_name, timeout).map(|c| c.signature)
}

pub(crate) fn open_raw_serial(port_name: &str) -> Result<Box<dyn SerialPort>> {
    ensure_port_not_in_use(port_name)?;
    serialport::new(port_name, ATMEGA_BAUD_RATE)
        .data_bits(DataBits::Eight)
        .parity(Parity::None)
        .stop_bits(StopBits::One)
        .flow_control(FlowControl::None)
        .timeout(Duration::from_millis(200))
        .open()
        .with_context(|| {
            crate::i18n::msg()
                .dbg_open_raw_fail
                .replace("{port}", port_name)
                .replace("{baud}", &ATMEGA_BAUD_RATE.to_string())
        })
}

fn send_stk_and_dump(port: &mut Box<dyn SerialPort>, seq: &mut u8, label: &str, body: &[u8]) {
    let frame = build_stk500v2_frame(*seq, body);
    *seq = seq.wrapping_add(1).max(1);

    let _ = port.clear(serialport::ClearBuffer::Input);
    println!(
        "  TX [{label}] ({} B) : {}",
        frame.len(),
        hex::encode(&frame)
    );
    if let Err(e) = port.write_all(&frame).and_then(|_| port.flush()) {
        eprintln!(
            "{}",
            crate::i18n::msg()
                .dbg_tx_error
                .replace("{err}", &e.to_string())
        );
        return;
    }

    let rx = read_bytes_for(port, Duration::from_millis(800));
    if rx.is_empty() {
        println!("{}", crate::i18n::msg().dbg_rx_none);
        return;
    }

    println!("  RX ({} B) : {}", rx.len(), hex::encode(&rx));
    if let Some((rseq, rbody, cs_ok)) = parse_stk500v2_frame(&rx) {
        let ascii: String = rbody
            .iter()
            .map(|&b| if b.is_ascii_graphic() { b as char } else { '.' })
            .collect();
        println!(
            "  Parsed STK500v2 : seq={rseq}, checksum_ok={cs_ok}, body={} (ascii: '{ascii}')",
            hex::encode(&rbody)
        );
    } else {
        let text = String::from_utf8_lossy(&rx);
        println!("  Non-STK500v2 ASCII : {:?}", text.trim());
    }
}

pub(crate) fn read_bytes_for(port: &mut Box<dyn SerialPort>, duration: Duration) -> Vec<u8> {
    let deadline = Instant::now() + duration;
    let mut out = Vec::new();
    let mut chunk = [0u8; 256];
    let mut last_rx: Option<Instant> = None;

    while Instant::now() < deadline {
        match port.read(&mut chunk) {
            Ok(n) if n > 0 => {
                out.extend_from_slice(&chunk[..n]);
                last_rx = Some(Instant::now());
            }
            Ok(_) => {}
            Err(e)
                if e.kind() == std::io::ErrorKind::TimedOut
                    || e.kind() == std::io::ErrorKind::WouldBlock =>
            {
                if let Some(t) = last_rx
                    && t.elapsed() >= Duration::from_millis(120)
                {
                    break;
                }
            }
            Err(_) => break,
        }
    }
    out
}

fn probe_mode(port_name: &str) -> Result<()> {
    println!(
        "{}",
        crate::i18n::msg()
            .dbg_detecting
            .replace("{port}", port_name)
    );

    // 1. Application test RaspberryPiModeOK + ping -> pong
    let app_pong = match SerialSession::open(port_name) {
        Ok(mut session) => {
            let _ = session.send_supervisor_handshake();
            session
                .query_until(&ProtoCommand::Ping, Duration::from_millis(800), |_, ev| {
                    matches!(ev, ProtocolEvent::Pong).then_some(true)
                })
                .unwrap_or(None)
                .unwrap_or(false)
        }
        Err(e) => {
            eprintln!(
                "{}",
                crate::i18n::msg()
                    .dbg_open_failed
                    .replace("{err}", &e.to_string())
            );
            return Ok(());
        }
    };

    if app_pong {
        println!("{}", crate::i18n::msg().dbg_mode_app);
        return Ok(());
    }
    println!("{}", crate::i18n::msg().dbg_no_pong);

    // 2. STK500v2 bootloader test CMD_SIGN_ON
    let mut port = open_raw_serial(port_name)?;
    let frame = build_stk500v2_frame(1, &[CMD_SIGN_ON]);
    let _ = port.clear(serialport::ClearBuffer::Input);
    port.write_all(&frame)?;
    port.flush()?;
    let rx = read_bytes_for(&mut port, Duration::from_millis(800));
    drop(port);

    if let Some((_, body, cs_ok)) = parse_stk500v2_frame(&rx) {
        let ascii: String = body
            .iter()
            .map(|&b| if b.is_ascii_graphic() { b as char } else { '.' })
            .collect();
        println!(
            "{}",
            crate::i18n::msg()
                .dbg_mode_bootloader
                .replace("{checksum_ok}", &cs_ok.to_string())
                .replace("{signature}", &ascii)
        );
    } else if !rx.is_empty() {
        println!(
            "{}",
            crate::i18n::msg()
                .dbg_unknown_bytes
                .replace("{hex}", &hex::encode(&rx))
        );
    } else {
        println!("{}", crate::i18n::msg().dbg_no_response);
    }

    Ok(())
}

fn pulse_dtr_rts(port_name: &str, toggle_dtr: bool, toggle_rts: bool) -> Result<()> {
    let mut port = open_raw_serial(port_name)?;
    println!(
        "{}",
        crate::i18n::msg()
            .dbg_pulse_start
            .replace("{port}", port_name)
            .replace("{dtr}", &toggle_dtr.to_string())
            .replace("{rts}", &toggle_rts.to_string())
    );

    if toggle_dtr {
        port.write_data_terminal_ready(false)
            .context("DTR=false failed")?;
    }
    if toggle_rts {
        port.write_request_to_send(false)
            .context("RTS=false failed")?;
    }
    std::thread::sleep(Duration::from_millis(120));

    if toggle_dtr {
        port.write_data_terminal_ready(true)
            .context("DTR=true failed")?;
    }
    if toggle_rts {
        port.write_request_to_send(true)
            .context("RTS=true failed")?;
    }
    std::thread::sleep(Duration::from_millis(120));

    let rx = read_bytes_for(&mut port, Duration::from_millis(500));
    if !rx.is_empty() {
        println!(
            "{}",
            crate::i18n::msg()
                .dbg_pulse_rx
                .replace("{hex}", &hex::encode(&rx))
        );
    } else {
        println!("{}", crate::i18n::msg().dbg_pulse_done);
    }
    Ok(())
}

fn test_avrdude_signature(port_name: &str, programmer: &str) -> Result<()> {
    let runner = AvrdudeRunner::locate_and_verify(None)?;
    println!(
        "{}",
        crate::i18n::msg()
            .dbg_avrdude_test
            .replace("{programmer}", programmer)
    );
    let mut args: Vec<OsString> = Vec::new();
    if let Some(conf) = &runner.config_path {
        args.push(OsString::from("-C"));
        args.push(conf.as_os_str().to_os_string());
    }
    for a in [
        "-p",
        ATMEGA2560_PART,
        "-c",
        programmer,
        "-P",
        port_name,
        "-b",
        &BOOTLOADER_BAUD.to_string(),
        "-D",
        "-U",
        "signature:r:-:h",
    ] {
        args.push(OsString::from(a));
    }

    let (status, _, _) =
        run_command_streaming(&runner.binary, &args).context("failed to run avrdude")?;
    println!("\n  Exit code : {:?}", status.code());
    Ok(())
}

fn extract_bootloader_from_board(port_name: &str) -> Result<()> {
    let avrdude = AvrdudeRunner::locate_and_verify(None)?;

    println!(
        "{}",
        crate::i18n::msg()
            .dbg_connecting
            .replace("{port}", port_name)
    );
    let mut session = SerialSession::open(port_name)?;
    let info = session.probe_board_info()?;
    if !info.is_idle_state_a() {
        let state = info
            .state
            .as_deref()
            .unwrap_or(&crate::i18n::msg().unknown_value);
        bail!(
            "{}",
            crate::i18n::msg()
                .dbg_extract_refused
                .replace("{state}", state)
        );
    }
    let auth_code = compute_update_auth(&info.to_auth_identity()?)?;
    session.arm_bootloader(&auth_code)?;
    drop(session);

    println!("{}", crate::i18n::msg().dbg_waiting_bootloader);
    std::thread::sleep(Duration::from_secs(9));

    let ts = Local::now().format("%Y%m%d_%H%M%S");
    let temp_full = std::env::temp_dir().join(format!("greenup_full_dump_{ts}.hex"));
    let read_res = avrdude.read_flash(port_name, &temp_full);
    if let Err(e) = read_res {
        let _ = std::fs::remove_file(&temp_full);
        return Err(e);
    }

    let full_flash = read_intel_hex_file(&temp_full)?;
    let _ = std::fs::remove_file(&temp_full);

    let Some(boot_bytes) = extract_bootloader_region(&full_flash) else {
        bail!(
            "{}",
            crate::i18n::msg()
                .dbg_no_bootloader_data
                .replace("{offset}", &format!("{ATMEGA2560_BOOTLOADER_OFFSET:05X}"))
                .replace("{size}", &full_flash.len().to_string())
        );
    };

    let out_dir = PathBuf::from(DEFAULT_BACKUPS_DIR);
    std::fs::create_dir_all(&out_dir)?;
    let hex_path = out_dir.join(format!("bootloader_{ts}.hex"));
    let bin_path = out_dir.join(format!("bootloader_{ts}.bin"));

    let boot_hex = encode_intel_hex_at(ATMEGA2560_BOOTLOADER_OFFSET, boot_bytes)?;
    std::fs::write(&hex_path, boot_hex)?;
    std::fs::write(&bin_path, boot_bytes)?;

    println!("{}", crate::i18n::msg().dbg_extract_ok);
    println!(
        "{}",
        crate::i18n::msg()
            .dbg_extract_range
            .replace("{start}", &format!("{ATMEGA2560_BOOTLOADER_OFFSET:05X}"))
            .replace(
                "{end}",
                &format!("{:05X}", ATMEGA2560_BOOTLOADER_OFFSET + boot_bytes.len())
            )
            .replace("{size}", &boot_bytes.len().to_string())
    );
    println!("    - SHA-256 : {}", sha256_hex(boot_bytes));
    println!("    - HEX     : {}", hex_path.display());
    println!("    - BIN     : {}", bin_path.display());
    Ok(())
}

/// Vérifie si le bootloader répond déjà à `CMD_SIGN_ON`, sinon arme le bootloader via l'applicatif
/// (`State:A` requis + `UpdateAuth:` + `0x1B`) et scrute `CMD_SIGN_ON` jusqu'à accroche.
fn enter_bootloader_and_catch(
    port_name: &str,
) -> Result<(Box<dyn SerialPort>, Option<BoardInfo>, String)> {
    // 1. Le bootloader est-il déjà actif ?
    if let Ok(mut raw) = open_raw_serial(port_name) {
        let sign_on = build_stk500v2_frame(1, &[CMD_SIGN_ON]);
        let _ = raw.clear(serialport::ClearBuffer::Input);
        if raw.write_all(&sign_on).and_then(|_| raw.flush()).is_ok() {
            let rx = read_bytes_for(&mut raw, Duration::from_millis(400));
            if let Some((_, body, true)) = parse_stk500v2_frame(&rx)
                && let Some(sig) = extract_sign_on_signature(&body)
            {
                println!("[+] Bootloader STK500v2 déjà actif ({sig}).");
                return Ok((raw, None, sig));
            }
        }
        drop(raw);
    }

    // 2. Sinon, passer proprement par l'applicatif (State:A + UpdateAuth + 0x1B)
    println!(
        "[*] Connexion à la borne sur {port_name} pour lire les infos et armer le bootloader..."
    );
    let mut session = SerialSession::open(port_name)?;
    let info = session.probe_board_info()?;
    if !info.is_idle_state_a() {
        let state = info.state.as_deref().unwrap_or("<inconnu>");
        bail!(
            "Opération refusée : la borne n'est pas au repos (State:{state} au lieu de State:A)."
        );
    }
    let auth_code = compute_update_auth(&info.to_auth_identity()?)?;
    session.arm_bootloader(&auth_code)?;
    drop(session);

    println!("[*] Bootloader armé. Scrutation active CMD_SIGN_ON (timeout 18 s)...");
    let deadline = Instant::now() + Duration::from_secs(18);
    let sign_on = build_stk500v2_frame(1, &[CMD_SIGN_ON]);
    let mut port: Option<Box<dyn SerialPort>> = None;

    while Instant::now() < deadline {
        if port.is_none() {
            match serialport::new(port_name, ATMEGA_BAUD_RATE)
                .data_bits(DataBits::Eight)
                .parity(Parity::None)
                .stop_bits(StopBits::One)
                .flow_control(FlowControl::None)
                .timeout(Duration::from_millis(80))
                .open()
            {
                Ok(p) => port = Some(p),
                Err(_) => {
                    std::thread::sleep(Duration::from_millis(150));
                    continue;
                }
            }
        }

        if let Some(p) = port.as_mut() {
            let _ = p.clear(serialport::ClearBuffer::Input);
            if p.write_all(&sign_on).and_then(|_| p.flush()).is_err() {
                port = None;
                std::thread::sleep(Duration::from_millis(150));
                continue;
            }
            let rx = read_bytes_for(p, Duration::from_millis(180));
            if let Some((_, body, true)) = parse_stk500v2_frame(&rx)
                && let Some(sig) = extract_sign_on_signature(&body)
            {
                let active_port = port.take().expect("port is Some");
                println!("[+] Bootloader STK500v2 accroché ({sig}).");
                return Ok((active_port, Some(info), sig));
            }
        }
    }

    bail!("Timeout en attente du bootloader STK500v2 sur '{port_name}' (18 s).")
}

fn print_hexdump(base_addr: usize, data: &[u8]) {
    for (row_idx, chunk) in data.chunks(16).enumerate() {
        let addr = base_addr + row_idx * 16;
        let hex_cols: Vec<String> = chunk.iter().map(|b| format!("{b:02X}")).collect();
        let ascii: String = chunk
            .iter()
            .map(|&b| {
                if (0x20..=0x7E).contains(&b) {
                    b as char
                } else {
                    '.'
                }
            })
            .collect();
        println!("    0x{addr:04X}: {:<47}  |{ascii}|", hex_cols.join(" "));
    }
}

fn print_identity_comparison(label: &str, eeprom_val: &Option<String>, uart_val: Option<&str>) {
    let ee_s = eeprom_val.as_deref().unwrap_or("<invalide>");
    if let Some(u) = uart_val {
        let status = if eeprom_val.as_deref() == Some(u) {
            "OK"
        } else {
            "DIFF"
        };
        println!("    - {label:<18} : EEPROM={ee_s:<12} | UART={u:<12} [{status}]");
    } else {
        println!("    - {label:<18} : EEPROM={ee_s}");
    }
}

fn read_eeprom_identity_debug(port_name: &str) -> Result<()> {
    let (mut port, app_info, _sig) = enter_bootloader_and_catch(port_name)?;
    let mut seq: u8 = 2;

    println!(
        "[*] Lecture EEPROM STK500v2 (0x0000..0x{:04X}, {} octets)...",
        EEPROM_IDENTITY_LEN - 1,
        EEPROM_IDENTITY_LEN
    );
    let read_res = read_eeprom_bytes(&mut port, &mut seq, 0, EEPROM_IDENTITY_LEN as u16);

    // Sortie propre du bootloader dans tous les cas pour redémarrer l'applicatif
    let _ = stk_exchange(
        &mut port,
        &mut seq,
        &[CMD_LEAVE_PROGMODE_ISP, 0x01, 0x01],
        Duration::from_millis(500),
    );
    drop(port);

    let data = read_res?;
    println!(
        "\n[+] Dump brut EEPROM (0x0000..0x{:04X}) :",
        data.len() - 1
    );
    print_hexdump(0, &data);

    println!("\n[*] Décodage des champs d'identité :");
    match parse_eeprom_board_identity(&data) {
        Some(ee) => {
            print_identity_comparison(
                "Reference",
                &ee.reference,
                app_info.as_ref().and_then(|i| i.reference.as_deref()),
            );
            print_identity_comparison(
                "SerialNumber",
                &ee.serial_number,
                app_info.as_ref().and_then(|i| i.serial_number.as_deref()),
            );
            print_identity_comparison(
                "SoftwareVersion",
                &ee.software_version,
                app_info
                    .as_ref()
                    .and_then(|i| i.software_version.as_deref()),
            );
            print_identity_comparison(
                "HardwareVersion",
                &ee.hardware_version,
                app_info
                    .as_ref()
                    .and_then(|i| i.hardware_version.as_deref()),
            );
            print_identity_comparison(
                "WeekYearProduction",
                &ee.week_year_production,
                app_info
                    .as_ref()
                    .and_then(|i| i.week_year_production.as_deref()),
            );
        }
        None => {
            println!("    [!] EEPROM vierge (0xFF) ou aucun champ d'identité ASCII valide trouvé.");
        }
    }

    println!("\n[+] CMD_LEAVE_PROGMODE_ISP envoyé : la borne redémarre en mode applicatif.");
    Ok(())
}

fn enter_bootloader_only_debug(port_name: &str) -> Result<()> {
    let (port, _app_info, sig) = enter_bootloader_and_catch(port_name)?;
    drop(port);
    println!(
        "[+] Bootloader maintenu actif ({sig}) sur {port_name}.\n    \
         Vous pouvez maintenant tester les options 2..5, 14 ou 16.\n    \
         Utilisez l'option 5 (CMD_LEAVE_PROGMODE_ISP) pour revenir en mode applicatif."
    );
    Ok(())
}

fn backup_full_eeprom_debug(port_name: &str) -> Result<()> {
    let (mut port, _app_info, _sig) = enter_bootloader_and_catch(port_name)?;
    let mut seq: u8 = 2;

    println!(
        "[*] Sauvegarde complète EEPROM STK500v2 (0x0000..0x{:04X}, {} octets)...",
        ATMEGA2560_EEPROM_SIZE - 1,
        ATMEGA2560_EEPROM_SIZE
    );
    let read_res = read_eeprom_bytes(&mut port, &mut seq, 0, ATMEGA2560_EEPROM_SIZE);

    // Sortie propre du bootloader dans tous les cas pour redémarrer l'applicatif
    let _ = stk_exchange(
        &mut port,
        &mut seq,
        &[CMD_LEAVE_PROGMODE_ISP, 0x01, 0x01],
        Duration::from_millis(500),
    );
    drop(port);

    let data = read_res?;
    let used_bytes = data.iter().filter(|&&b| b != 0xFF).count();

    let ts = Local::now().format("%Y%m%d_%H%M%S");
    let out_dir = PathBuf::from(DEFAULT_BACKUPS_DIR);
    std::fs::create_dir_all(&out_dir)?;
    let bin_path = out_dir.join(format!("eeprom_{ts}.bin"));
    let hex_path = out_dir.join(format!("eeprom_{ts}.hex"));

    let ihex_content = encode_intel_hex_at(0, &data)?;
    std::fs::write(&bin_path, &data)?;
    std::fs::write(&hex_path, ihex_content)?;

    println!("\n[+] Backup complet EEPROM enregistré !");
    println!(
        "    - Taille  : {} octets ({used_bytes} octets != 0xFF)",
        data.len()
    );
    println!("    - SHA-256 : {}", sha256_hex(&data));
    println!("    - BIN     : {}", bin_path.display());
    println!("    - HEX     : {}", hex_path.display());

    if let Some(ee) = parse_eeprom_board_identity(&data) {
        println!("\n[*] Aperçu identité (0x0000..0x0020) :");
        print_identity_comparison("Reference", &ee.reference, None);
        print_identity_comparison("SerialNumber", &ee.serial_number, None);
        print_identity_comparison("SoftwareVersion", &ee.software_version, None);
        print_identity_comparison("HardwareVersion", &ee.hardware_version, None);
        print_identity_comparison("WeekYearProduction", &ee.week_year_production, None);
    }

    println!("\n[+] CMD_LEAVE_PROGMODE_ISP envoyé : la borne redémarre en mode applicatif.");
    Ok(())
}

/// Interactive STK500v2 bootloader diagnostic menu.
pub fn run_debug_menu(port_name: &str) -> Result<()> {
    let theme = ColorfulTheme {
        prompt_prefix: style(String::new()),
        prompt_suffix: style(String::new()),
        success_prefix: style(String::new()),
        success_suffix: style(String::new()),
        error_prefix: style(String::new()),
        active_item_prefix: style("❯ ".to_string()).for_stderr().green(),
        inactive_item_prefix: style("  ".to_string()).for_stderr(),
        ..ColorfulTheme::default()
    };

    let mut seq: u8 = 1;

    loop {
        println!();
        println!("==============================================================");
        println!(
            "{}",
            crate::i18n::msg()
                .dbg_menu_title
                .replace("{port}", port_name)
        );
        println!("==============================================================");
        println!();

        let m = crate::i18n::msg();
        let items = [
            m.dbg_item_detect.as_str(),
            m.dbg_item_sign_on.as_str(),
            m.dbg_item_get_param.as_str(),
            m.dbg_item_enter_prog.as_str(),
            m.dbg_item_leave_prog.as_str(),
            m.dbg_item_full_seq.as_str(),
            m.dbg_item_pulse_both.as_str(),
            m.dbg_item_pulse_dtr.as_str(),
            m.dbg_item_pulse_rts.as_str(),
            m.dbg_item_avrdude_stk.as_str(),
            m.dbg_item_avrdude_wiring.as_str(),
            m.dbg_item_ping.as_str(),
            m.dbg_item_extract.as_str(),
            "14. Lire l'identité borne depuis l'EEPROM en bootloader (auto-entrée + comparaison + sortie)",
            "15. Entrer en bootloader et le maintenir actif (UpdateAuth + 0x1B + CMD_SIGN_ON)",
            "16. Sauvegarder l'EEPROM complète (4 Ko, 0x0000..0x0FFF) en .bin et .hex",
            m.dbg_item_back.as_str(),
        ];

        let choice = Select::with_theme(&theme)
            .items(&items)
            .default(0)
            .interact()?;

        println!();
        let res: Result<()> = match choice {
            0 => probe_mode(port_name),
            1 => {
                let mut port = open_raw_serial(port_name)?;
                send_stk_and_dump(&mut port, &mut seq, "CMD_SIGN_ON", &[CMD_SIGN_ON]);
                Ok(())
            }
            2 => {
                let mut port = open_raw_serial(port_name)?;
                for (name, id) in [
                    ("HW_VER (0x90)", 0x90u8),
                    ("SW_MAJOR (0x91)", 0x91),
                    ("SW_MINOR (0x92)", 0x92),
                    ("VTARGET (0x94)", 0x94),
                ] {
                    send_stk_and_dump(&mut port, &mut seq, name, &[CMD_GET_PARAMETER, id]);
                }
                Ok(())
            }
            3 => {
                let mut port = open_raw_serial(port_name)?;
                let body = [
                    CMD_ENTER_PROGMODE_ISP,
                    200,
                    100,
                    25,
                    32,
                    0,
                    0x53,
                    3,
                    0xAC,
                    0x53,
                    0x00,
                    0x00,
                ];
                send_stk_and_dump(&mut port, &mut seq, "CMD_ENTER_PROGMODE_ISP", &body);
                Ok(())
            }
            4 => {
                let mut port = open_raw_serial(port_name)?;
                send_stk_and_dump(
                    &mut port,
                    &mut seq,
                    "CMD_LEAVE_PROGMODE_ISP",
                    &[CMD_LEAVE_PROGMODE_ISP, 0x01, 0x01],
                );
                Ok(())
            }
            5 => {
                let mut port = open_raw_serial(port_name)?;
                send_stk_and_dump(&mut port, &mut seq, "CMD_SIGN_ON", &[CMD_SIGN_ON]);
                let enter_body = [
                    CMD_ENTER_PROGMODE_ISP,
                    200,
                    100,
                    25,
                    32,
                    0,
                    0x53,
                    3,
                    0xAC,
                    0x53,
                    0x00,
                    0x00,
                ];
                send_stk_and_dump(&mut port, &mut seq, "CMD_ENTER_PROGMODE_ISP", &enter_body);
                send_stk_and_dump(
                    &mut port,
                    &mut seq,
                    "CMD_LEAVE_PROGMODE_ISP",
                    &[CMD_LEAVE_PROGMODE_ISP, 0x01, 0x01],
                );
                Ok(())
            }
            6 => pulse_dtr_rts(port_name, true, true),
            7 => pulse_dtr_rts(port_name, true, false),
            8 => pulse_dtr_rts(port_name, false, true),
            9 => test_avrdude_signature(port_name, "stk500v2"),
            10 => test_avrdude_signature(port_name, "wiring"),
            11 => {
                let mut session = SerialSession::open(port_name)?;
                let ok = session
                    .query_until(&ProtoCommand::Ping, Duration::from_secs(1), |_, ev| {
                        matches!(ev, ProtocolEvent::Pong).then_some(true)
                    })?
                    .unwrap_or(false);
                let m = crate::i18n::msg();
                println!(
                    "{}",
                    m.dbg_ping_result.replace(
                        "{result}",
                        if ok {
                            &m.dbg_ping_ok
                        } else {
                            &m.dbg_ping_timeout
                        }
                    )
                );
                Ok(())
            }
            12 => extract_bootloader_from_board(port_name),
            13 => read_eeprom_identity_debug(port_name),
            14 => enter_bootloader_only_debug(port_name),
            15 => backup_full_eeprom_debug(port_name),
            _ => return Ok(()),
        };

        if let Err(e) = res {
            eprintln!(
                "{}",
                crate::i18n::msg()
                    .dbg_error
                    .replace("{err}", &format!("{e:#}"))
            );
        }

        println!();
        let _: String = Input::with_theme(&theme)
            .with_prompt(crate::i18n::msg().dbg_press_enter.as_str())
            .allow_empty(true)
            .interact_text()
            .unwrap_or_default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stk500v2_sign_on_frame_and_roundtrip() {
        let frame = build_stk500v2_frame(1, &[CMD_SIGN_ON]);
        assert_eq!(frame, vec![0x1B, 0x01, 0x00, 0x01, 0x0E, 0x01, 0x14]);

        let (seq, body, cs_ok) = parse_stk500v2_frame(&frame).expect("must parse");
        assert_eq!(seq, 1);
        assert_eq!(body, vec![CMD_SIGN_ON]);
        assert!(cs_ok);
    }

    #[test]
    fn extracts_avrisp2_sign_on_signature() {
        let mut resp_body = vec![CMD_SIGN_ON, 0x00, 8];
        resp_body.extend_from_slice(b"AVRISP_2");
        let resp_frame = build_stk500v2_frame(1, &resp_body);
        let (_, parsed_body, cs_ok) = parse_stk500v2_frame(&resp_frame).expect("must parse");
        assert!(cs_ok);
        assert_eq!(
            extract_sign_on_signature(&parsed_body).as_deref(),
            Some("AVRISP_2")
        );
        assert_eq!(extract_sign_on_signature(&[CMD_SIGN_ON, 0xC0, 0]), None);
        assert_eq!(extract_sign_on_signature(&[CMD_GET_PARAMETER, 0x00]), None);
    }

    #[test]
    fn eeprom_stk_frame_helpers_and_quirk_encoding() {
        assert_eq!(
            build_load_address_body(0x0000),
            [CMD_LOAD_ADDRESS, 0x00, 0x00, 0x00, 0x00]
        );
        assert_eq!(
            build_load_address_body(0x0020),
            [CMD_LOAD_ADDRESS, 0x00, 0x00, 0x00, 0x10]
        );
        assert_eq!(
            build_read_eeprom_body(EEPROM_IDENTITY_LEN as u16),
            [CMD_READ_EEPROM_ISP, 0x00, 0x21, 0x20]
        );

        let mut reply = vec![CMD_READ_EEPROM_ISP, STATUS_CMD_OK];
        reply.extend_from_slice(b"058001");
        reply.push(STATUS_CMD_OK);
        assert_eq!(
            parse_read_eeprom_reply(&reply, 6).as_deref(),
            Some(b"058001".as_slice())
        );
        assert_eq!(parse_read_eeprom_reply(&reply, 5), None);
        reply[1] = 0xC0;
        assert_eq!(parse_read_eeprom_reply(&reply, 6), None);
    }

    #[test]
    fn parses_eeprom_board_identity_and_rejects_blank_or_garbage() {
        let mut raw = [0xFFu8; EEPROM_IDENTITY_LEN];
        assert_eq!(parse_eeprom_board_identity(&raw), None);
        assert_eq!(parse_eeprom_board_identity(&raw[..10]), None);

        raw[0x00..0x07].copy_from_slice(b"058001\0");
        raw[0x07..0x0E].copy_from_slice(b"123456\0");
        raw[0x0E..0x15].copy_from_slice(b"011902\0");
        raw[0x15..0x1C].copy_from_slice(b"020101\0");
        raw[0x1C..0x21].copy_from_slice(b"1223\0");

        let id = parse_eeprom_board_identity(&raw).expect("valid EEPROM identity");
        assert_eq!(id.reference.as_deref(), Some("058001"));
        assert_eq!(id.serial_number.as_deref(), Some("123456"));
        assert_eq!(id.software_version.as_deref(), Some("V01.19.02"));
        assert_eq!(id.hardware_version.as_deref(), Some("V02.01.01"));
        assert_eq!(id.week_year_production.as_deref(), Some("12W23"));

        let garbage = [0x41u8; EEPROM_IDENTITY_LEN];
        assert_eq!(parse_eeprom_board_identity(&garbage), None);
    }
}
