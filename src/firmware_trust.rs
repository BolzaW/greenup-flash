use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use chrono::Local;
use serde::{Deserialize, Serialize};

use crate::intel_hex::{ATMEGA2560_BOOTLOADER_OFFSET, strip_bootloader_and_trim_ff};
use crate::patch::sha256_hex;
use crate::serial_client::BoardInfo;
use crate::whitelist::{OfficialFirmwareEntry, find_whitelisted_official};

/// Realistic minimum size of a Legrand Green'up Premium firmware (bytes).
pub const MIN_FIRMWARE_APP_SIZE: usize = 80_000;

/// Vital UART/bootloader protocol strings that must be present in the binary
/// to ensure the station remains reachable and recoverable after flashing.
const REQUIRED_LEGRAND_MARKERS: &[&[u8]] = &[b"UpdateCodeOK", b"RaspberryPiModeOK", b"State:"];

/// Cryptographic receipt generated next to a `.hex` backup to prove its integrity and provenance.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct BackupMetadata {
    pub schema_version: u32,
    pub created_at: String,
    pub serial_number: String,
    pub hardware_version: Option<String>,
    pub reference: Option<String>,
    pub week_year_production: Option<String>,
    pub software_version: Option<String>,
    pub size: usize,
    pub sha256: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub eeprom_file: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub eeprom_sha256: Option<String>,
}

/// Result of the 3-level trust evaluation before any direct flash.
#[derive(Debug, Clone)]
pub enum FirmwareTrust<'a> {
    /// Level 1: present in the official/frozen SHA-256 whitelist.
    Level1Whitelisted(&'a OfficialFirmwareEntry),
    /// Level 2: intact local backup verified by `.meta.json` for this specific station.
    Level2VerifiedBackup(BackupMetadata),
    /// Level 3: unverified binary explicitly allowed on the CLI (`--allow-unverified`) after sanity checks.
    Level3UnverifiedExpert { size: usize, sha256: String },
}

/// Returns the path of the `.meta.json` companion file associated with a `.hex`.
pub fn metadata_path_for(hex_path: &Path) -> PathBuf {
    hex_path.with_extension("meta.json")
}

/// Writes the `.meta.json` receipt next to a `.hex` file backed up from an authenticated station.
pub fn write_backup_metadata(
    hex_path: &Path,
    info: &BoardInfo,
    trimmed_binary: &[u8],
) -> Result<PathBuf> {
    write_backup_metadata_with_eeprom(hex_path, info, trimmed_binary, None, None)
}

/// Writes the `.meta.json` receipt next to a `.hex` file, optionally linking a companion EEPROM backup.
pub fn write_backup_metadata_with_eeprom(
    hex_path: &Path,
    info: &BoardInfo,
    trimmed_binary: &[u8],
    eeprom_file: Option<String>,
    eeprom_sha256: Option<String>,
) -> Result<PathBuf> {
    let serial = info
        .serial_number
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .with_context(|| crate::i18n::msg().trust_meta_serial_missing.clone())?;

    let meta = BackupMetadata {
        schema_version: 1,
        created_at: Local::now().to_rfc3339(),
        serial_number: serial.to_string(),
        hardware_version: info.hardware_version.clone(),
        reference: info.reference.clone(),
        week_year_production: info.week_year_production.clone(),
        software_version: info.software_version.clone(),
        size: trimmed_binary.len(),
        sha256: sha256_hex(trimmed_binary),
        eeprom_file,
        eeprom_sha256,
    };

    let meta_path = metadata_path_for(hex_path);
    let json = serde_json::to_string_pretty(&meta)
        .with_context(|| crate::i18n::msg().trust_meta_serialize_fail.clone())?;
    std::fs::write(&meta_path, json).with_context(|| {
        crate::i18n::msg()
            .trust_meta_write_fail
            .replace("{path}", &meta_path.display().to_string())
    })?;

    Ok(meta_path)
}

/// Loads the companion `.meta.json` receipt if it exists next to the `.hex`.
pub fn load_backup_metadata(hex_path: &Path) -> Result<Option<BackupMetadata>> {
    let meta_path = metadata_path_for(hex_path);
    if !meta_path.exists() {
        return Ok(None);
    }

    let raw = std::fs::read_to_string(&meta_path).with_context(|| {
        crate::i18n::msg()
            .trust_meta_read_fail
            .replace("{path}", &meta_path.display().to_string())
    })?;
    let meta: BackupMetadata = serde_json::from_str(&raw).with_context(|| {
        crate::i18n::msg()
            .trust_meta_invalid
            .replace("{path}", &meta_path.display().to_string())
    })?;
    Ok(Some(meta))
}

/// Cross-cutting structural checks (AVR ATmega2560 + vital Legrand markers)
/// applied systematically to any firmware outside the whitelist.
pub fn verify_avr_legrand_sanity(raw_binary: &[u8]) -> Result<()> {
    let m = crate::i18n::msg();
    // 1. Absolute bootloader protection (>= 0x3E000)
    if raw_binary.len() > ATMEGA2560_BOOTLOADER_OFFSET
        && raw_binary[ATMEGA2560_BOOTLOADER_OFFSET..]
            .iter()
            .any(|&b| b != 0xFF)
    {
        bail!(
            "{}",
            m.trust_bootloader_protected
                .replace("{offset}", &format!("{:05X}", ATMEGA2560_BOOTLOADER_OFFSET))
        );
    }

    // 2. Consistent application size
    let app = strip_bootloader_and_trim_ff(raw_binary);
    if app.len() < MIN_FIRMWARE_APP_SIZE || app.len() > ATMEGA2560_BOOTLOADER_OFFSET {
        bail!(
            "{}",
            m.trust_invalid_size
                .replace("{size}", &app.len().to_string())
                .replace("{min}", &MIN_FIRMWARE_APP_SIZE.to_string())
                .replace("{max}", &ATMEGA2560_BOOTLOADER_OFFSET.to_string())
        );
    }

    // 3. Valid AVR ATmega2560 reset vector: JMP instruction (1001 010k kkkk 110k -> word & 0xFE0E == 0x940C)
    let reset_word = u16::from_le_bytes([app[0], app[1]]);
    if (reset_word & 0xFE0E) != 0x940C {
        bail!(
            "{}",
            m.trust_invalid_reset_vector
                .replace("{word}", &format!("{reset_word:04X}"))
        );
    }

    // 4. Legrand structural fingerprint: vital strings to keep the station reachable over UART
    for marker in REQUIRED_LEGRAND_MARKERS {
        if !contains_subslice(app, marker) {
            let label = String::from_utf8_lossy(marker);
            bail!("{}", m.trust_missing_marker.replace("{label}", &label));
        }
    }

    Ok(())
}

/// Local pre-validation (before opening the serial port) to fail as early as possible on an invalid file.
pub fn precheck_firmware_before_connect(
    hex_path: &Path,
    raw_binary: &[u8],
    allow_unverified: bool,
) -> Result<Option<BackupMetadata>> {
    let m = crate::i18n::msg();
    if find_whitelisted_official(raw_binary).is_some() {
        return Ok(None);
    }

    verify_avr_legrand_sanity(raw_binary)?;

    let trimmed = strip_bootloader_and_trim_ff(raw_binary);
    let trimmed_sha = sha256_hex(trimmed);

    match load_backup_metadata(hex_path)? {
        Some(meta) => {
            if meta.size != trimmed.len() || meta.sha256 != trimmed_sha {
                if allow_unverified {
                    eprintln!("{}", m.trust_meta_mismatch_ignored);
                    return Ok(None);
                }
                bail!(
                    "{}",
                    m.trust_meta_mismatch_err
                        .replace("{exp_size}", &meta.size.to_string())
                        .replace("{exp_sha}", &meta.sha256)
                        .replace("{act_size}", &trimmed.len().to_string())
                        .replace("{act_sha}", &trimmed_sha)
                );
            }
            Ok(Some(meta))
        }
        None => {
            if !allow_unverified {
                bail!(
                    "{}",
                    m.trust_unapproved_err
                        .replace("{path}", &hex_path.display().to_string())
                );
            }
            Ok(None)
        }
    }
}

/// Finalizes the offline trust decision (`rescue` mode, no station identity read over UART).
///
/// - Level 1 (Whitelist): allowed directly.
/// - Level 2 (intact `.meta.json` backup + AVR/Legrand checks OK): allowed without serial-number cross-check.
/// - Level 3 (`--allow-unverified`): allowed after AVR/Legrand checks and `FLASH` confirmation.
pub fn resolve_trust_offline<'a>(
    raw_binary: &[u8],
    verified_meta: Option<BackupMetadata>,
    allow_unverified: bool,
) -> Result<FirmwareTrust<'a>> {
    let m = crate::i18n::msg();
    if let Some(entry) = find_whitelisted_official(raw_binary) {
        return Ok(FirmwareTrust::Level1Whitelisted(entry));
    }

    if let Some(meta) = verified_meta {
        return Ok(FirmwareTrust::Level2VerifiedBackup(meta));
    }

    if allow_unverified {
        let trimmed = strip_bootloader_and_trim_ff(raw_binary);
        let trimmed_sha = sha256_hex(trimmed);
        return Ok(FirmwareTrust::Level3UnverifiedExpert {
            size: trimmed.len(),
            sha256: trimmed_sha,
        });
    }

    bail!("{}", m.trust_not_approved_l1_l2)
}

/// Finalizes the trust decision (Levels 1, 2 or 3) once the station identity has been read over UART.
pub fn resolve_trust_with_board<'a>(
    raw_binary: &[u8],
    verified_meta: Option<BackupMetadata>,
    board_info: &BoardInfo,
    allow_unverified: bool,
) -> Result<FirmwareTrust<'a>> {
    let m = crate::i18n::msg();
    if let Some(entry) = find_whitelisted_official(raw_binary) {
        return Ok(FirmwareTrust::Level1Whitelisted(entry));
    }

    let trimmed = strip_bootloader_and_trim_ff(raw_binary);
    let trimmed_sha = sha256_hex(trimmed);

    if let Some(meta) = verified_meta {
        match check_board_hardware_match(&meta, board_info) {
            Ok(()) => return Ok(FirmwareTrust::Level2VerifiedBackup(meta)),
            Err(mismatch_msg) => {
                if !allow_unverified {
                    bail!("{mismatch_msg}");
                }
                eprintln!(
                    "{}",
                    m.trust_level2_fallback
                        .replace("{msg}", &mismatch_msg.to_string())
                );
            }
        }
    }

    if allow_unverified {
        return Ok(FirmwareTrust::Level3UnverifiedExpert {
            size: trimmed.len(),
            sha256: trimmed_sha,
        });
    }

    bail!("{}", m.trust_not_approved_l1_l2)
}

fn check_board_hardware_match(meta: &BackupMetadata, board: &BoardInfo) -> Result<()> {
    let m = crate::i18n::msg();
    let connected_sn = board
        .serial_number
        .as_deref()
        .map(str::trim)
        .unwrap_or(&m.unknown_value);

    if meta.serial_number.trim() != connected_sn {
        bail!(
            "{}",
            m.trust_sn_mismatch
                .replace("{meta_sn}", &meta.serial_number)
                .replace("{board_sn}", connected_sn)
        );
    }

    let hw_checks = [
        (
            "HardwareVersion",
            meta.hardware_version.as_deref(),
            board.hardware_version.as_deref(),
        ),
        (
            "Reference",
            meta.reference.as_deref(),
            board.reference.as_deref(),
        ),
        (
            "WeekYearProduction",
            meta.week_year_production.as_deref(),
            board.week_year_production.as_deref(),
        ),
    ];

    for (field, expected, actual) in hw_checks {
        if let (Some(exp), Some(act)) = (expected, actual)
            && exp.trim() != act.trim()
        {
            bail!(
                "{}",
                m.trust_hw_mismatch
                    .replace("{field}", field)
                    .replace("{exp}", exp)
                    .replace("{act}", act)
            );
        }
    }

    Ok(())
}

fn contains_subslice(haystack: &[u8], needle: &[u8]) -> bool {
    !needle.is_empty() && haystack.windows(needle.len()).any(|w| w == needle)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_valid_synthetic_fw() -> Vec<u8> {
        let mut fw = vec![0xAA; 100_000];
        // ATmega2560 JMP reset vector
        fw[0] = 0x0C;
        fw[1] = 0x94;
        fw[2] = 0xA9;
        fw[3] = 0x0E;
        fw[1000..1012].copy_from_slice(b"UpdateCodeOK");
        fw[2000..2017].copy_from_slice(b"RaspberryPiModeOK");
        fw[3000..3006].copy_from_slice(b"State:");
        fw
    }

    fn make_board(sn: &str) -> BoardInfo {
        BoardInfo {
            port: "/dev/ttyUSB0".to_string(),
            ping_ok: true,
            software_version: Some("01.18.10".to_string()),
            about: None,
            hardware_version: Some("00.01".to_string()),
            serial_number: Some(sn.to_string()),
            reference: Some("049043".to_string()),
            week_year_production: Some("4222".to_string()),
            state: Some("A".to_string()),
            error_code: None,
        }
    }

    #[test]
    fn sanity_checks_accept_valid_avr_legrand_binary() {
        let fw = make_valid_synthetic_fw();
        assert!(verify_avr_legrand_sanity(&fw).is_ok());
    }

    #[test]
    fn sanity_checks_reject_bootloader_writes() {
        let mut fw = vec![0xFF; 262_144];
        let base = make_valid_synthetic_fw();
        fw[..base.len()].copy_from_slice(&base);
        // Trailing 0xFF at >= 0x3E000 is harmless, non-0xFF must fail
        fw[ATMEGA2560_BOOTLOADER_OFFSET] = 0x00;
        let err = verify_avr_legrand_sanity(&fw).unwrap_err();
        assert!(err.to_string().contains("bootloader"));
    }

    #[test]
    fn sanity_checks_reject_bad_reset_vector_and_missing_markers() {
        let mut bad_vec = make_valid_synthetic_fw();
        bad_vec[0] = 0x00;
        bad_vec[1] = 0x00;
        assert!(verify_avr_legrand_sanity(&bad_vec).is_err());

        let mut no_markers = vec![0xAA; 100_000];
        no_markers[0] = 0x0C;
        no_markers[1] = 0x94;
        assert!(verify_avr_legrand_sanity(&no_markers).is_err());

        let small = vec![0x0C; 10_000];
        assert!(verify_avr_legrand_sanity(&small).is_err());
    }

    #[test]
    fn metadata_roundtrip_and_three_level_trust_resolution() {
        let dir = std::env::temp_dir().join(format!("greenup_trust_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let hex_path = dir.join("backup_test.hex");
        std::fs::write(&hex_path, ":00000001FF\n").unwrap();

        let fw = make_valid_synthetic_fw();
        let board = make_board("SN123456");
        let meta_path = write_backup_metadata(&hex_path, &board, &fw).unwrap();
        assert!(meta_path.exists());

        // Precheck passes with matching .meta.json
        let loaded = precheck_firmware_before_connect(&hex_path, &fw, false)
            .unwrap()
            .expect("metadata should load");

        // Same board -> Level 2
        let trust = resolve_trust_with_board(&fw, Some(loaded.clone()), &board, false).unwrap();
        assert!(matches!(trust, FirmwareTrust::Level2VerifiedBackup(_)));
        assert_eq!(loaded.week_year_production.as_deref(), Some("4222"));

        // Different hardware field (e.g. WeekYearProduction) -> rejected without --allow-unverified
        let mut diff_hw_board = make_board("SN123456");
        diff_hw_board.week_year_production = Some("0123".to_string());
        assert!(
            resolve_trust_with_board(&fw, Some(loaded.clone()), &diff_hw_board, false).is_err()
        );

        // Different board without --allow-unverified -> rejected
        let other_board = make_board("SN999999");
        assert!(resolve_trust_with_board(&fw, Some(loaded.clone()), &other_board, false).is_err());

        // Different board WITH --allow-unverified -> Level 3
        let trust3 = resolve_trust_with_board(&fw, Some(loaded), &other_board, true).unwrap();
        assert!(matches!(
            trust3,
            FirmwareTrust::Level3UnverifiedExpert { .. }
        ));

        // Tampered binary fails integrity check
        let mut tampered = fw.clone();
        tampered[5000] ^= 0xFF;
        assert!(precheck_firmware_before_connect(&hex_path, &tampered, false).is_err());

        // Offline trust resolution (rescue mode)
        let loaded_again = precheck_firmware_before_connect(&hex_path, &fw, false)
            .unwrap()
            .expect("meta present");
        let offline_l2 = resolve_trust_offline(&fw, Some(loaded_again), false).unwrap();
        assert!(matches!(offline_l2, FirmwareTrust::Level2VerifiedBackup(_)));
        assert!(resolve_trust_offline(&fw, None, false).is_err());
        let offline_l3 = resolve_trust_offline(&fw, None, true).unwrap();
        assert!(matches!(
            offline_l3,
            FirmwareTrust::Level3UnverifiedExpert { .. }
        ));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn backup_metadata_eeprom_fields_are_optional_and_roundtrip() {
        // Legacy JSON without eeprom_file / eeprom_sha256 must still deserialize cleanly
        let legacy_json = r#"{
            "schema_version": 1,
            "created_at": "2026-12-01T10:00:00+01:00",
            "serial_number": "123456",
            "hardware_version": "V02.01.01",
            "reference": "058001",
            "week_year_production": "4222",
            "software_version": "V01.19.02",
            "size": 147602,
            "sha256": "abc"
        }"#;
        let legacy: BackupMetadata = serde_json::from_str(legacy_json).unwrap();
        assert_eq!(legacy.eeprom_file, None);
        assert_eq!(legacy.eeprom_sha256, None);
        let serialized_legacy = serde_json::to_string(&legacy).unwrap();
        assert!(!serialized_legacy.contains("eeprom_file"));

        let mut with_ee = legacy;
        with_ee.eeprom_file = Some("backup_011902.eeprom.hex".into());
        with_ee.eeprom_sha256 = Some("deadbeef".into());
        let serialized = serde_json::to_string(&with_ee).unwrap();
        let decoded: BackupMetadata = serde_json::from_str(&serialized).unwrap();
        assert_eq!(
            decoded.eeprom_file.as_deref(),
            Some("backup_011902.eeprom.hex")
        );
        assert_eq!(decoded.eeprom_sha256.as_deref(), Some("deadbeef"));
    }
}
