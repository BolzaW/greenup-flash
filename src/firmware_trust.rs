use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use chrono::Local;
use serde::{Deserialize, Serialize};

use crate::intel_hex::{ATMEGA2560_BOOTLOADER_OFFSET, strip_bootloader_and_trim_ff};
use crate::patch::sha256_hex;
use crate::serial_client::BoardInfo;
use crate::whitelist::{OfficialFirmwareEntry, find_whitelisted_official};

/// Taille minimale réaliste d'un firmware Legrand Green'up Premium (octets).
pub const MIN_FIRMWARE_APP_SIZE: usize = 80_000;

/// Chaînes vitales du protocole UART/bootloader devant impérativement exister dans le binaire
/// pour garantir que la borne reste joignable et récupérable après flash.
const REQUIRED_LEGRAND_MARKERS: &[&[u8]] =
    &[b"UpdateCodeOK", b"RaspberryPiModeOK", b"State:"];

/// Reçu cryptographique généré à côté d'un backup `.hex` pour prouver son intégrité et sa provenance.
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
}

/// Résultat de l'évaluation de confiance à 3 niveaux avant tout flash direct.
#[derive(Debug, Clone)]
pub enum FirmwareTrust<'a> {
    /// Niveau 1 : présent dans la whitelist SHA-256 officielle/figée.
    Level1Whitelisted(&'a OfficialFirmwareEntry),
    /// Niveau 2 : sauvegarde locale intacte vérifiée par `.meta.json` pour cette borne précise.
    Level2VerifiedBackup(BackupMetadata),
    /// Niveau 3 : binaire non vérifié autorisé explicitement en CLI (`--allow-unverified`) après sanity checks.
    Level3UnverifiedExpert { size: usize, sha256: String },
}

/// Retourne le chemin du fichier compagnon `.meta.json` associé à un `.hex`.
pub fn metadata_path_for(hex_path: &Path) -> PathBuf {
    hex_path.with_extension("meta.json")
}

/// Écrit le reçu `.meta.json` à côté d'un fichier `.hex` sauvegardé depuis une borne authentifiée.
pub fn write_backup_metadata(
    hex_path: &Path,
    info: &BoardInfo,
    trimmed_binary: &[u8],
) -> Result<PathBuf> {
    let serial = info
        .serial_number
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .context("Impossible d'écrire le reçu .meta.json : numéro de série borne manquant")?;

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
    };

    let meta_path = metadata_path_for(hex_path);
    let json = serde_json::to_string_pretty(&meta)
        .context("Impossible de sérialiser les métadonnées de sauvegarde")?;
    std::fs::write(&meta_path, json).with_context(|| {
        format!(
            "Impossible d'écrire le fichier de métadonnées : {}",
            meta_path.display()
        )
    })?;

    Ok(meta_path)
}

/// Charge le reçu `.meta.json` compagnon s'il existe à côté du `.hex`.
pub fn load_backup_metadata(hex_path: &Path) -> Result<Option<BackupMetadata>> {
    let meta_path = metadata_path_for(hex_path);
    if !meta_path.exists() {
        return Ok(None);
    }

    let raw = std::fs::read_to_string(&meta_path).with_context(|| {
        format!(
            "Impossible de lire le fichier de métadonnées : {}",
            meta_path.display()
        )
    })?;
    let meta: BackupMetadata = serde_json::from_str(&raw).with_context(|| {
        format!(
            "Reçu .meta.json invalide ou corrompu : {}",
            meta_path.display()
        )
    })?;
    Ok(Some(meta))
}

/// Contrôles structurels transversaux (AVR ATmega2560 + marqueurs vitaux Legrand)
/// appliqués systématiquement sur tout firmware hors whitelist.
pub fn verify_avr_legrand_sanity(raw_binary: &[u8]) -> Result<()> {
    // 1. Protection absolue du bootloader (>= 0x3E000)
    if raw_binary.len() > ATMEGA2560_BOOTLOADER_OFFSET
        && raw_binary[ATMEGA2560_BOOTLOADER_OFFSET..]
            .iter()
            .any(|&b| b != 0xFF)
    {
        bail!(
            "Sécurité bootloader : ce .hex contient des octets en zone bootloader (>= 0x{:05X}). \
             Flash refusé pour protéger le bootloader STK500v2.",
            ATMEGA2560_BOOTLOADER_OFFSET
        );
    }

    // 2. Taille applicative cohérente
    let app = strip_bootloader_and_trim_ff(raw_binary);
    if app.len() < MIN_FIRMWARE_APP_SIZE || app.len() > ATMEGA2560_BOOTLOADER_OFFSET {
        bail!(
            "Taille applicative incohérente pour ATmega2560 Green'up ({} octets, attendu entre {} et {} octets).",
            app.len(),
            MIN_FIRMWARE_APP_SIZE,
            ATMEGA2560_BOOTLOADER_OFFSET
        );
    }

    // 3. Vecteur de reset AVR ATmega2560 valide : instruction JMP (1001 010k kkkk 110k -> word & 0xFE0E == 0x940C)
    let reset_word = u16::from_le_bytes([app[0], app[1]]);
    if (reset_word & 0xFE0E) != 0x940C {
        bail!(
            "Table de vecteurs AVR invalide à l'adresse 0x0000 (opcode 0x{reset_word:04X}, instruction JMP ATmega2560 attendue). \
             Ce fichier ne semble pas être un firmware ATmega2560 valide."
        );
    }

    // 4. Empreinte structurelle Legrand : chaînes vitales pour garder la borne joignable sur UART
    for marker in REQUIRED_LEGRAND_MARKERS {
        if !contains_subslice(app, marker) {
            let label = String::from_utf8_lossy(marker);
            bail!(
                "Empreinte Legrand absente : chaîne vitale '{label}' introuvable dans le binaire. \
                 Flash refusé pour éviter de bloquer la communication série ou l'entrée en bootloader."
            );
        }
    }

    Ok(())
}

/// Pré-validation locale (avant d'ouvrir le port série) afin d'échouer au plus tôt sur un fichier invalide.
pub fn precheck_firmware_before_connect(
    hex_path: &Path,
    raw_binary: &[u8],
    allow_unverified: bool,
) -> Result<Option<BackupMetadata>> {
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
                    eprintln!(
                        "[!] Reçu .meta.json non concordant (fichier modifié/corrompu ?), ignoré car --allow-unverified est actif."
                    );
                    return Ok(None);
                }
                bail!(
                    "Intégrité compromise : le fichier .hex ne correspond plus à son reçu .meta.json \
                     (attendu {} octets / {}, obtenu {} octets / {}).",
                    meta.size,
                    meta.sha256,
                    trimmed.len(),
                    trimmed_sha
                );
            }
            Ok(Some(meta))
        }
        None => {
            if !allow_unverified {
                bail!(
                    "Fichier refusé : binaire absent de la whitelist et aucun reçu .meta.json trouvé à côté de '{}'.\n\
                     - Seuls les firmwares de la whitelist (Niveau 1) ou vos propres backups avec .meta.json (Niveau 2) sont autorisés.\n\
                     - Experts CLI uniquement : ajoutez --allow-unverified pour passer en Niveau 3 (avec contrôles AVR/Legrand).",
                    hex_path.display()
                );
            }
            Ok(None)
        }
    }
}

/// Finalise la décision de confiance (Niveaux 1, 2 ou 3) une fois l'identité de la borne lue sur UART.
pub fn resolve_trust_with_board<'a>(
    raw_binary: &[u8],
    verified_meta: Option<BackupMetadata>,
    board_info: &BoardInfo,
    allow_unverified: bool,
) -> Result<FirmwareTrust<'a>> {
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
                eprintln!("[!] {mismatch_msg} — passage en Niveau 3 (--allow-unverified).");
            }
        }
    }

    if allow_unverified {
        return Ok(FirmwareTrust::Level3UnverifiedExpert {
            size: trimmed.len(),
            sha256: trimmed_sha,
        });
    }

    bail!("Fichier non approuvé par les niveaux de confiance 1 et 2.")
}

fn check_board_hardware_match(meta: &BackupMetadata, board: &BoardInfo) -> Result<()> {
    let connected_sn = board
        .serial_number
        .as_deref()
        .map(str::trim)
        .unwrap_or("<inconnu>");

    if meta.serial_number.trim() != connected_sn {
        bail!(
            "Fichier refusé (Niveau 2) : ce backup appartient à une autre borne (SN du backup : '{}', borne connectée : '{}').\n\
             Utilisez --allow-unverified en CLI (Niveau 3) si vous assumez ce flash sur une autre borne.",
            meta.serial_number,
            connected_sn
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
                "Fichier refusé (Niveau 2) : identité matérielle '{field}' différente (backup : '{exp}', borne : '{act}').\n\
                 Utilisez --allow-unverified en CLI (Niveau 3) si vous assumez ce flash."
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

        let _ = std::fs::remove_dir_all(&dir);
    }
}
