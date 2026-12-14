use std::io::Read;

use anyhow::{Context, Result, bail};
use bzip2_rs::DecoderReader;

use crate::patch::sha256_hex;

const BSDIFF_MAGIC: &[u8; 8] = b"BSDIFF40";

const BSDIFF_011777_TO_011902: &[u8] =
    include_bytes!("../patches/patch_v01_17_77_to_v01_19_02.bsdiff");
const BSDIFF_011810_TO_011902: &[u8] =
    include_bytes!("../patches/patch_v01_18_10_to_v01_19_02.bsdiff");

const V01_19_02_SIZE: usize = 147_602;
const V01_19_02_SHA256: &str = "830209a58f51c6e92db305cf4c8b3eb00d0e155b3d95c208623a29b8e62d65bd";

/// Définition d'un patch officiel `bsdiff` embarqué permettant de mettre à jour une version
/// officielle Legrand antérieure vers `V01.19.02` avec double vérification SHA-256.
#[derive(Debug, Clone, Copy)]
pub struct OfficialUpdatePatch {
    pub mcu: &'static str,
    pub source_version: &'static str,
    pub source_size: usize,
    pub source_sha256: &'static str,
    pub target_version: &'static str,
    pub target_size: usize,
    pub target_sha256: &'static str,
    pub bsdiff_bytes: &'static [u8],
}

/// Catalogue des mises à jour officielles `bsdiff` embarquées dans le binaire.
pub const OFFICIAL_UPDATE_PATCHES: &[OfficialUpdatePatch] = &[
    OfficialUpdatePatch {
        mcu: "ATmega2560",
        source_version: "011777",
        source_size: 146_028,
        source_sha256: "d46a6bd65804804a0783ae166b05f906705cf26e2cc84edbc96c6c760a5e04af",
        target_version: "011902",
        target_size: V01_19_02_SIZE,
        target_sha256: V01_19_02_SHA256,
        bsdiff_bytes: BSDIFF_011777_TO_011902,
    },
    OfficialUpdatePatch {
        mcu: "ATmega2560",
        source_version: "011810",
        source_size: 149_696,
        source_sha256: "94a3aa47be855ef9c832c6fc4e43e124b1c7c8a39f0c641a00b0fa402673a04b",
        target_version: "011902",
        target_size: V01_19_02_SIZE,
        target_sha256: V01_19_02_SHA256,
        bsdiff_bytes: BSDIFF_011810_TO_011902,
    },
];

impl OfficialUpdatePatch {
    /// Recherche un patch `bsdiff` officiel correspondant au buffer source via son SHA-256 exact.
    pub fn find_matching_source(source_bytes: &[u8]) -> Option<&'static Self> {
        OFFICIAL_UPDATE_PATCHES.iter().find(|u| {
            source_bytes.len() >= u.source_size
                && sha256_hex(&source_bytes[..u.source_size]) == u.source_sha256
        })
    }

    /// Recherche un patch `bsdiff` officiel compatible avec une version firmware (ex: `"V01.18.10"` ou `"011810"`).
    pub fn find_by_source_version(fw_version: &str) -> Option<&'static Self> {
        let compact: String = fw_version.chars().filter(|c| c.is_ascii_digit()).collect();
        OFFICIAL_UPDATE_PATCHES
            .iter()
            .find(|u| u.source_version == compact)
    }

    /// Applique le patch `BSDIFF40` en mémoire avec double vérification SHA-256 (source + cible).
    pub fn apply(&self, source_bytes: &[u8]) -> Result<Vec<u8>> {
        if source_bytes.len() < self.source_size {
            bail!(
                "Taille source inattendue pour la mise à jour V{} -> V{} : attendu {} octets, reçu {} octets",
                self.source_version,
                self.target_version,
                self.source_size,
                source_bytes.len()
            );
        }

        let source_slice = &source_bytes[..self.source_size];
        let actual_source_sha = sha256_hex(source_slice);
        if actual_source_sha != self.source_sha256 {
            bail!(
                "SHA-256 source non reconnu pour V{} -> V{} : attendu {}, calculé {}",
                self.source_version,
                self.target_version,
                self.source_sha256,
                actual_source_sha
            );
        }

        let target = apply_bsdiff40(source_slice, self.bsdiff_bytes).with_context(|| {
            format!(
                "Échec d'application du patch bsdiff V{} -> V{}",
                self.source_version, self.target_version
            )
        })?;

        if target.len() != self.target_size {
            bail!(
                "Taille cible incohérente après bsdiff : attendu {} octets, obtenu {} octets",
                self.target_size,
                target.len()
            );
        }

        let actual_target_sha = sha256_hex(&target);
        if actual_target_sha != self.target_sha256 {
            bail!(
                "Échec du contrôle d'intégrité SHA-256 post-update : attendu {}, calculé {}",
                self.target_sha256,
                actual_target_sha
            );
        }

        Ok(target)
    }
}

/// Applique un fichier patch au format standard `BSDIFF40` (3 flux bzip2 : control, diff, extra)
/// en Rust pur sans dépendance C ni code `unsafe`.
pub fn apply_bsdiff40(old: &[u8], patch: &[u8]) -> Result<Vec<u8>> {
    if patch.len() < 32 {
        bail!("Patch BSDIFF40 tronqué (en-tête < 32 octets)");
    }
    if &patch[0..8] != BSDIFF_MAGIC {
        bail!("Signature magique BSDIFF40 invalide");
    }

    let ctrl_len = decode_offtin(&patch[8..16])?;
    let diff_len = decode_offtin(&patch[16..24])?;
    let new_size = decode_offtin(&patch[24..32])?;

    if ctrl_len < 0 || diff_len < 0 || new_size < 0 {
        bail!(
            "En-tête BSDIFF40 corrompu (valeurs négatives : ctrl={ctrl_len}, diff={diff_len}, new={new_size})"
        );
    }

    let ctrl_len = usize::try_from(ctrl_len).context("ctrl_len dépasse usize")?;
    let diff_len = usize::try_from(diff_len).context("diff_len dépasse usize")?;
    let new_size = usize::try_from(new_size).context("new_size dépasse usize")?;

    let ctrl_start = 32usize;
    let diff_start = ctrl_start
        .checked_add(ctrl_len)
        .context("Dépassement d'offset ctrl_len")?;
    let extra_start = diff_start
        .checked_add(diff_len)
        .context("Dépassement d'offset diff_len")?;

    if extra_start > patch.len() {
        bail!(
            "Patch BSDIFF40 tronqué : blocs ({extra_start} octets) dépassent la taille du fichier ({})",
            patch.len()
        );
    }

    let mut ctrl_stream = DecoderReader::new(&patch[ctrl_start..diff_start]);
    let mut diff_stream = DecoderReader::new(&patch[diff_start..extra_start]);
    let mut extra_stream = DecoderReader::new(&patch[extra_start..]);

    let mut new_buf = vec![0u8; new_size];
    let mut old_pos: i64 = 0;
    let mut new_pos: usize = 0;

    while new_pos < new_size {
        let mut ctrl_raw = [0u8; 24];
        ctrl_stream
            .read_exact(&mut ctrl_raw)
            .context("Lecture impossible du bloc de contrôle BSDIFF40")?;

        let add_len = decode_offtin(&ctrl_raw[0..8])?;
        let copy_len = decode_offtin(&ctrl_raw[8..16])?;
        let seek_off = decode_offtin(&ctrl_raw[16..24])?;

        if add_len < 0 || copy_len < 0 {
            bail!("Tuple de contrôle BSDIFF40 invalide (add={add_len}, copy={copy_len})");
        }

        let add_len = usize::try_from(add_len).context("add_len dépasse usize")?;
        let copy_len = usize::try_from(copy_len).context("copy_len dépasse usize")?;

        // 1. Bloc diff (addition octet à octet mod 256 avec `old`)
        let add_end = new_pos
            .checked_add(add_len)
            .filter(|&end| end <= new_size)
            .context("Bloc diff BSDIFF40 hors limites")?;
        diff_stream
            .read_exact(&mut new_buf[new_pos..add_end])
            .context("Lecture impossible du bloc diff BSDIFF40")?;

        let old_len_i64 = i64::try_from(old.len()).unwrap_or(i64::MAX);
        for i in 0..add_len {
            let idx = old_pos + i as i64;
            if idx >= 0 && idx < old_len_i64 {
                new_buf[new_pos + i] = new_buf[new_pos + i].wrapping_add(old[idx as usize]);
            }
        }

        new_pos = add_end;
        old_pos += add_len as i64;

        // 2. Bloc extra (copie directe)
        let copy_end = new_pos
            .checked_add(copy_len)
            .filter(|&end| end <= new_size)
            .context("Bloc extra BSDIFF40 hors limites")?;
        extra_stream
            .read_exact(&mut new_buf[new_pos..copy_end])
            .context("Lecture impossible du bloc extra BSDIFF40")?;

        new_pos = copy_end;
        old_pos += seek_off;
    }

    Ok(new_buf)
}

/// Décode un entier signé 64 bits au format `offtin` de `bsdiff` (little-endian signe-magnitude).
fn decode_offtin(bytes: &[u8]) -> Result<i64> {
    if bytes.len() != 8 {
        bail!("offtin attend exactement 8 octets");
    }
    let mut y = i64::from(bytes[7] & 0x7F);
    for &b in bytes[0..7].iter().rev() {
        y = (y << 8) | i64::from(b);
    }
    if (bytes[7] & 0x80) != 0 {
        y = -y;
    }
    Ok(y)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_bsdiff_headers_are_valid_and_target_v01_19_02() {
        assert_eq!(OFFICIAL_UPDATE_PATCHES.len(), 2);
        for patch in OFFICIAL_UPDATE_PATCHES {
            assert_eq!(&patch.bsdiff_bytes[0..8], BSDIFF_MAGIC);
            let target_size = decode_offtin(&patch.bsdiff_bytes[24..32]).unwrap();
            assert_eq!(target_size as usize, patch.target_size);
            assert_eq!(patch.target_version, "011902");
            assert_eq!(patch.source_sha256.len(), 64);
            assert_eq!(patch.target_sha256.len(), 64);
        }
    }

    #[test]
    fn decode_offtin_handles_positive_and_negative_values() {
        // +147602 = 0x024092
        assert_eq!(
            decode_offtin(&[0x92, 0x40, 0x02, 0x00, 0x00, 0x00, 0x00, 0x00]).unwrap(),
            147_602
        );
        // -42 = 0x2A with sign bit 0x80 on MSB
        assert_eq!(
            decode_offtin(&[0x2A, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x80]).unwrap(),
            -42
        );
    }

    #[test]
    fn real_hex_files_update_cleanly_to_v01_19_02_when_present_locally() {
        // Test d'intégration local si le dossier ../hex du développeur est présent
        let cases = [
            ("../hex/FirmwareBoardA-V01_17_77.hex", "011777"),
            ("../hex/FirmwareBoardA-V01;18;10.hex", "011810"),
        ];
        for (rel_path, expected_ver) in cases {
            let path = std::path::Path::new(rel_path);
            if path.exists() {
                let raw = crate::intel_hex::read_intel_hex_file(path).unwrap();
                let updater = OfficialUpdatePatch::find_matching_source(&raw)
                    .expect("official updater should match local hex");
                assert_eq!(updater.source_version, expected_ver);
                let updated = updater
                    .apply(&raw)
                    .expect("bsdiff update must produce exact V01.19.02");
                assert_eq!(updated.len(), V01_19_02_SIZE);
                assert_eq!(sha256_hex(&updated), V01_19_02_SHA256);
            }
        }
    }

    #[test]
    fn apply_bsdiff40_decodes_valid_patch_and_rejects_corrupted_inputs() {
        // Patch BSDIFF40 minimal valide : old=b"ABCD" -> add=[1,2,0xFF,0] -> b"BDBD" + extra=b"XYZ" => b"BDBDXYZ"
        const MINI_PATCH: [u8; 153] = [
            66, 83, 68, 73, 70, 70, 52, 48, 41, 0, 0, 0, 0, 0, 0, 0, 42, 0, 0, 0, 0, 0, 0, 0, 7, 0,
            0, 0, 0, 0, 0, 0, 66, 90, 104, 49, 49, 65, 89, 38, 83, 89, 42, 244, 41, 244, 0, 0, 5,
            64, 0, 76, 8, 32, 0, 33, 153, 3, 52, 209, 89, 67, 28, 93, 201, 20, 225, 66, 64, 171,
            208, 167, 208, 66, 90, 104, 49, 49, 65, 89, 38, 83, 89, 169, 152, 197, 244, 0, 0, 0,
            192, 0, 240, 0, 0, 0, 160, 0, 33, 154, 104, 51, 77, 19, 60, 93, 201, 20, 225, 66, 66,
            166, 99, 23, 208, 66, 90, 104, 49, 49, 65, 89, 38, 83, 89, 115, 164, 7, 119, 0, 0, 0,
            2, 0, 0, 112, 32, 0, 33, 152, 25, 132, 97, 119, 36, 83, 133, 9, 7, 58, 64, 119, 112,
        ];

        let out = apply_bsdiff40(b"ABCD", &MINI_PATCH).expect("valid BSDIFF40 patch must decode");
        assert_eq!(out, b"BDBDXYZ");

        // Rejets structurels
        assert!(apply_bsdiff40(b"ABCD", &MINI_PATCH[..16]).is_err());

        let mut bad_magic = MINI_PATCH;
        bad_magic[0] = b'X';
        assert!(apply_bsdiff40(b"ABCD", &bad_magic).is_err());

        let mut neg_ctrl = MINI_PATCH;
        neg_ctrl[15] |= 0x80;
        assert!(apply_bsdiff40(b"ABCD", &neg_ctrl).is_err());

        let mut oob_len = MINI_PATCH;
        oob_len[8] = 0xFF;
        oob_len[9] = 0xFF;
        assert!(apply_bsdiff40(b"ABCD", &oob_len).is_err());

        assert!(apply_bsdiff40(b"ABCD", &MINI_PATCH[..100]).is_err());
    }

    #[test]
    fn official_update_patch_lookup_and_source_validation() {
        assert_eq!(
            OfficialUpdatePatch::find_by_source_version("V01.18.10")
                .unwrap()
                .source_version,
            "011810"
        );
        assert!(OfficialUpdatePatch::find_by_source_version("V99.99.99").is_none());

        let updater = &OFFICIAL_UPDATE_PATCHES[0];
        assert!(updater.apply(&[0u8; 100]).is_err());
        assert!(updater.apply(&vec![0xAAu8; updater.source_size]).is_err());
    }
}
