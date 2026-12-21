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
use crate::serial_client::{SerialSession, ensure_port_not_in_use};

const STK_MESSAGE_START: u8 = 0x1B;
const STK_TOKEN: u8 = 0x0E;

const CMD_SIGN_ON: u8 = 0x01;
const CMD_GET_PARAMETER: u8 = 0x03;
const CMD_ENTER_PROGMODE_ISP: u8 = 0x10;
const CMD_LEAVE_PROGMODE_ISP: u8 = 0x11;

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

/// Active polling at cold start: sends `CMD_SIGN_ON` every ~200 ms on `port_name`
/// to catch the STK500v2 bootloader during its 5 s boot window (UART1).
///
/// As soon as a valid `AVRISP_2` response is received (checksum OK), immediately releases the serial port
/// so that `avrdude` can take over.
pub fn catch_bootloader_on_boot(port_name: &str, timeout: Duration) -> Result<String> {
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
                drop(port);
                return Ok(sig);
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

fn open_raw_serial(port_name: &str) -> Result<Box<dyn SerialPort>> {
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

fn read_bytes_for(port: &mut Box<dyn SerialPort>, duration: Duration) -> Vec<u8> {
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
}
