use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use greenup_driver::ATMEGA_BAUD_RATE;
use serialport::{DataBits, FlowControl, Parity, SerialPort, StopBits};

use crate::bootloader_debug::{
    ATMEGA2560_EEPROM_SIZE, CMD_LEAVE_PROGMODE_ISP, CMD_LOAD_ADDRESS, CMD_SIGN_ON,
    EepromBoardIdentity, STATUS_CMD_OK, build_stk500v2_frame, extract_sign_on_signature,
    parse_stk500v2_frame, read_bytes_for, read_eeprom_bytes, stk_exchange,
};
use crate::i18n;
use crate::intel_hex::{encode_intel_hex_at, read_intel_hex_file};
use crate::serial_client::ensure_port_not_in_use;

/// STK500v2 command opcode for writing internal EEPROM (`UART1` only on Legrand bootloader).
pub const CMD_PROGRAM_EEPROM_ISP: u8 = 0x15;

/// Total size of the ATmega2560 internal EEPROM (4 KB).
pub const EEPROM_SIZE: usize = ATMEGA2560_EEPROM_SIZE as usize;

/// Maximum payload per `CMD_PROGRAM_EEPROM_ISP` frame (bootloader `msg_buf` = 260 bytes, 10-byte header).
pub const EEPROM_WRITE_CHUNK_MAX: usize = 64;

/// Builds the STK500v2 `CMD_LOAD_ADDRESS` body for **writing** EEPROM via `CMD_PROGRAM_EEPROM_ISP`.
///
/// Quirk of Legrand `bootloader.c`:
/// - `CMD_LOAD_ADDRESS` shifts the 32-bit big-endian value left by 1 (`address = raw << 1`).
/// - `CMD_PROGRAM_EEPROM_ISP` shifts back right by 1 (`ee_addr = address >> 1`), so `raw` MUST equal `byte_addr`.
/// - Contrast with `CMD_READ_EEPROM_ISP`, which uses `EEAR = (uint16_t)address` directly (requiring `byte_addr >> 1`).
pub fn build_load_address_eeprom_write_body(byte_addr: u32) -> [u8; 5] {
    let raw = byte_addr.to_be_bytes();
    [CMD_LOAD_ADDRESS, raw[0], raw[1], raw[2], raw[3]]
}

/// Builds the STK500v2 `CMD_PROGRAM_EEPROM_ISP` body (`10`-byte header followed by payload bytes).
pub fn build_program_eeprom_body(data: &[u8]) -> Vec<u8> {
    let len = (data.len() as u16).to_be_bytes();
    let mut body = Vec::with_capacity(10 + data.len());
    body.push(CMD_PROGRAM_EEPROM_ISP);
    body.push(len[0]);
    body.push(len[1]);
    // Remaining 7 ISP header bytes (mode, delay, cmd1, cmd2, cmd3, poll1, poll2) are unused by the bootloader.
    body.extend_from_slice(&[0x00; 7]);
    body.extend_from_slice(data);
    body
}

/// Computes the companion `.eeprom.hex` backup path next to a firmware `.hex` file.
///
/// Example: `backups/backup_011902_20261222_120000.hex` -> `backups/backup_011902_20261222_120000.eeprom.hex`.
pub fn eeprom_backup_path_for(hex_path: &Path) -> PathBuf {
    let file_name = hex_path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "backup.hex".to_string());
    let stem = file_name
        .strip_suffix(".hex")
        .or_else(|| file_name.strip_suffix(".HEX"))
        .unwrap_or(&file_name);
    hex_path.with_file_name(format!("{stem}.eeprom.hex"))
}

/// Saves a 4 KB EEPROM image as Intel HEX at address `0x0000`.
pub fn write_eeprom_ihex(path: &Path, data: &[u8]) -> Result<()> {
    let m = i18n::msg();
    if data.len() != EEPROM_SIZE {
        bail!(
            "{}",
            m.eeprom_invalid_size
                .replace("{expected}", &EEPROM_SIZE.to_string())
                .replace("{actual}", &data.len().to_string())
        );
    }
    let content = encode_intel_hex_at(0, data)?;
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent).with_context(|| {
            m.err_parent_dir
                .replace("{path}", &parent.display().to_string())
        })?;
    }
    std::fs::write(path, content).with_context(|| {
        m.err_write_file
            .replace("{path}", &path.display().to_string())
    })?;
    Ok(())
}

/// Loads a 4 KB EEPROM image from either Intel HEX (`.hex`/`.eep`) or raw binary (`.bin`).
///
/// Strictly enforces an exact decoded size of `4096` bytes to prevent accidentally
/// feeding a firmware image or truncated dump into `restore-eeprom`.
pub fn load_eeprom_file(path: &Path) -> Result<Vec<u8>> {
    let m = i18n::msg();
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();

    let data = if ext == "bin" {
        std::fs::read(path).with_context(|| {
            m.eeprom_read_file_fail
                .replace("{path}", &path.display().to_string())
        })?
    } else if ext == "hex" || ext == "eep" {
        read_intel_hex_file(path)?
    } else {
        // Fallback: inspect leading byte to distinguish Intel HEX (':') from raw binary
        let raw = std::fs::read(path).with_context(|| {
            m.eeprom_read_file_fail
                .replace("{path}", &path.display().to_string())
        })?;
        if raw.starts_with(b":") {
            read_intel_hex_file(path)?
        } else {
            raw
        }
    };

    if data.len() != EEPROM_SIZE {
        bail!(
            "{}",
            m.eeprom_invalid_size
                .replace("{expected}", &EEPROM_SIZE.to_string())
                .replace("{actual}", &data.len().to_string())
        );
    }

    Ok(data)
}

/// Splits the differences between `current` and `target` into contiguous `(start_addr, bytes)`
/// chunks bounded by `max_chunk`, avoiding unnecessary EEPROM writes on identical bytes.
pub fn compute_diff_runs(current: &[u8], target: &[u8], max_chunk: usize) -> Vec<(u16, Vec<u8>)> {
    let len = current.len().min(target.len());
    let chunk_cap = max_chunk.max(1);
    let mut runs = Vec::new();
    let mut i = 0;

    while i < len {
        if current[i] == target[i] {
            i += 1;
            continue;
        }
        let start = i;
        while i < len && current[i] != target[i] && (i - start) < chunk_cap {
            i += 1;
        }
        runs.push((start as u16, target[start..i].to_vec()));
    }

    runs
}

/// Writes only bytes that differ between `current` and `target` into internal EEPROM
/// via an active STK500v2 bootloader session. Returns the number of bytes written.
pub fn write_eeprom_diff(
    port: &mut Box<dyn SerialPort>,
    seq: &mut u8,
    current: &[u8],
    target: &[u8],
) -> Result<usize> {
    if current.len() != EEPROM_SIZE || target.len() != EEPROM_SIZE {
        bail!(
            "{}",
            i18n::msg()
                .eeprom_invalid_size
                .replace("{expected}", &EEPROM_SIZE.to_string())
                .replace("{actual}", &target.len().to_string())
        );
    }

    let runs = compute_diff_runs(current, target, EEPROM_WRITE_CHUNK_MAX);
    let mut written = 0usize;

    for (addr, chunk) in runs {
        let load_resp = stk_exchange(
            port,
            seq,
            &build_load_address_eeprom_write_body(u32::from(addr)),
            Duration::from_millis(800),
        )?;
        if load_resp.len() < 2 || load_resp[0] != CMD_LOAD_ADDRESS || load_resp[1] != STATUS_CMD_OK
        {
            bail!(
                "{}",
                i18n::msg()
                    .eeprom_write_addr_refused
                    .replace("{addr}", &format!("0x{addr:04X}"))
                    .replace("{resp}", &hex::encode(&load_resp))
            );
        }

        // Scale timeout generously for ATmega2560 byte-by-byte EEPROM programming (~3.3 ms/byte)
        let write_timeout = Duration::from_millis(800 + (chunk.len() as u64) * 15);
        let prog_resp = stk_exchange(port, seq, &build_program_eeprom_body(&chunk), write_timeout)?;
        if prog_resp.len() < 2
            || prog_resp[0] != CMD_PROGRAM_EEPROM_ISP
            || prog_resp[1] != STATUS_CMD_OK
        {
            bail!(
                "{}",
                i18n::msg()
                    .eeprom_write_refused
                    .replace("{addr}", &format!("0x{addr:04X}"))
                    .replace("{resp}", &hex::encode(&prog_resp))
            );
        }

        written += chunk.len();
    }

    Ok(written)
}

/// Opens `port_name`, polls `CMD_SIGN_ON` until the STK500v2 bootloader answers (or `timeout` expires),
/// and returns the open serial handle along with the signature (e.g. `"AVRISP_2"`).
pub fn open_and_catch_bootloader(
    port_name: &str,
    timeout: Duration,
) -> Result<(Box<dyn SerialPort>, String)> {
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
                let active_port = port.take().expect("port is Some");
                return Ok((active_port, sig));
            }
        }
    }

    bail!(
        "{}",
        i18n::msg()
            .rescue_timeout
            .replace("{port}", port_name)
            .replace("{secs}", &timeout.as_secs().to_string())
    )
}

/// Reads the full 4 KB EEPROM during an already-active bootloader session without leaving
/// the bootloader, so `avrdude.read_flash` can run immediately afterwards.
pub fn dump_full_eeprom_keeping_bootloader(port_name: &str, out_path: &Path) -> Result<Vec<u8>> {
    let (mut port, _sig) = open_and_catch_bootloader(port_name, Duration::from_secs(5))?;
    let mut seq: u8 = 2;
    let data = read_eeprom_bytes(&mut port, &mut seq, 0, ATMEGA2560_EEPROM_SIZE)?;
    drop(port);
    write_eeprom_ihex(out_path, &data)?;
    Ok(data)
}

/// Sends `CMD_LEAVE_PROGMODE_ISP` on an active bootloader session (best effort) to reboot into app mode.
pub fn leave_bootloader(port: &mut Box<dyn SerialPort>, seq: &mut u8) {
    let _ = stk_exchange(
        port,
        seq,
        &[CMD_LEAVE_PROGMODE_ISP, 0x01, 0x01],
        Duration::from_millis(500),
    );
}

/// Checks whether two decoded EEPROM identities refer to the same physical station.
///
/// Compares `Reference`, `SerialNumber`, `HardwareVersion`, and `WeekYearProduction`
/// (ignores `SoftwareVersion`, which naturally changes across firmware updates).
/// Returns `Ok(())` when compatible, or `Err(description)` listing mismatches.
pub fn check_eeprom_identity_match(
    current: &EepromBoardIdentity,
    target: &EepromBoardIdentity,
) -> std::result::Result<(), Vec<String>> {
    let checks = [
        (
            "Reference",
            current.reference.as_deref(),
            target.reference.as_deref(),
        ),
        (
            "SerialNumber",
            current.serial_number.as_deref(),
            target.serial_number.as_deref(),
        ),
        (
            "HardwareVersion",
            current.hardware_version.as_deref(),
            target.hardware_version.as_deref(),
        ),
        (
            "WeekYearProduction",
            current.week_year_production.as_deref(),
            target.week_year_production.as_deref(),
        ),
    ];

    let mut diffs = Vec::new();
    for (field, cur, tgt) in checks {
        if let (Some(c), Some(t)) = (cur, tgt)
            && c.trim() != t.trim()
        {
            diffs.push(format!("{field}: board={c} vs file={t}"));
        }
    }

    if diffs.is_empty() { Ok(()) } else { Err(diffs) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn eeprom_write_frame_builders_match_bootloader_quirk() {
        // Unshifted byte address for CMD_PROGRAM_EEPROM_ISP (unlike CMD_READ_EEPROM_ISP)
        assert_eq!(
            build_load_address_eeprom_write_body(0x0337),
            [CMD_LOAD_ADDRESS, 0x00, 0x00, 0x03, 0x37]
        );
        let payload = [0xAA, 0xBB, 0xCC];
        let body = build_program_eeprom_body(&payload);
        assert_eq!(body.len(), 13);
        assert_eq!(body[0], CMD_PROGRAM_EEPROM_ISP);
        assert_eq!(&body[1..3], &[0x00, 0x03]);
        assert_eq!(&body[3..10], &[0x00; 7]);
        assert_eq!(&body[10..], &payload);
    }

    #[test]
    fn diff_runs_skip_equal_bytes_and_split_large_chunks() {
        let mut cur = vec![0xFFu8; 200];
        let mut tgt = cur.clone();
        assert!(compute_diff_runs(&cur, &tgt, 64).is_empty());

        // Single scattered bytes
        tgt[0] = 0x11;
        tgt[10] = 0x22;
        tgt[199] = 0x33;
        let runs = compute_diff_runs(&cur, &tgt, 64);
        assert_eq!(
            runs,
            vec![(0, vec![0x11]), (10, vec![0x22]), (199, vec![0x33])]
        );

        // Contiguous run exceeding max_chunk (70 bytes -> 64 + 6)
        cur = vec![0x00u8; 100];
        tgt = cur.clone();
        for (idx, b) in tgt[5..75].iter_mut().enumerate() {
            *b = (idx + 1) as u8;
        }
        let runs = compute_diff_runs(&cur, &tgt, 64);
        assert_eq!(runs.len(), 2);
        assert_eq!(runs[0].0, 5);
        assert_eq!(runs[0].1.len(), 64);
        assert_eq!(runs[1].0, 69);
        assert_eq!(runs[1].1.len(), 6);
    }

    #[test]
    fn eeprom_backup_path_and_file_roundtrip() {
        assert_eq!(
            eeprom_backup_path_for(Path::new("backups/backup_011902_20261222.hex")),
            PathBuf::from("backups/backup_011902_20261222.eeprom.hex")
        );

        let dir = std::env::temp_dir().join(format!(
            "greenup_eeprom_unit_{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();

        let mut data = vec![0xFFu8; EEPROM_SIZE];
        data[0..6].copy_from_slice(b"058001");
        data[0x0337..0x033B].copy_from_slice(&11_746_031u32.to_le_bytes());

        let hex_path = dir.join("test.eeprom.hex");
        let bin_path = dir.join("test.eeprom.bin");
        let bad_path = dir.join("bad.bin");

        write_eeprom_ihex(&hex_path, &data).unwrap();
        std::fs::write(&bin_path, &data).unwrap();
        std::fs::write(&bad_path, vec![0xAAu8; 512]).unwrap();

        assert_eq!(load_eeprom_file(&hex_path).unwrap(), data);
        assert_eq!(load_eeprom_file(&bin_path).unwrap(), data);
        assert!(load_eeprom_file(&bad_path).is_err());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn eeprom_identity_match_checks_hardware_fields_only() {
        let a = EepromBoardIdentity {
            reference: Some("058001".into()),
            serial_number: Some("015184".into()),
            software_version: Some("V01.19.02".into()),
            hardware_version: Some("V02.01.01".into()),
            week_year_production: Some("42W22".into()),
        };
        let mut b = a.clone();
        b.software_version = Some("V00.11.92".into());
        assert!(check_eeprom_identity_match(&a, &b).is_ok());

        b.serial_number = Some("999999".into());
        let diffs = check_eeprom_identity_match(&a, &b).unwrap_err();
        assert_eq!(diffs.len(), 1);
        assert!(diffs[0].contains("SerialNumber"));
    }
}
