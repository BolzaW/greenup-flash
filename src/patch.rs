use serde::Deserialize;
use sha2::{Digest, Sha256};
use thiserror::Error;

const PATCH_011902_TO_001191: &str = include_str!("../patches/patch_v01_19_02_to_v00_11_91.json");
const PATCH_001190_TO_001191: &str = include_str!("../patches/patch_v00_11_90_to_v00_11_91.json");

#[derive(Debug, Error)]
pub enum PatchError {
    #[error("Manifeste JSON invalide : {0}")]
    InvalidManifest(#[from] serde_json::Error),

    #[error("Données hexadécimales invalides au segment {offset_hex} : {source}")]
    InvalidSegmentHex {
        offset_hex: String,
        source: hex::FromHexError,
    },

    #[error(
        "Incohérence de longueur au segment {offset_hex} : attendu {expected}, décodé {actual}"
    )]
    SegmentLengthMismatch {
        offset_hex: String,
        expected: usize,
        actual: usize,
    },

    #[error("Taille source inattendue : attendu {expected} octets, reçu {actual} octets")]
    SourceSizeMismatch { expected: usize, actual: usize },

    #[error("SHA-256 source non reconnu : attendu {expected}, calculé {actual}")]
    SourceHashMismatch { expected: String, actual: String },

    #[error("Échec du contrôle d'intégrité post-patch : attendu {expected}, calculé {actual}")]
    TargetHashMismatch { expected: String, actual: String },
}

#[derive(Debug, Clone, Deserialize)]
pub struct PatchSegment {
    pub offset: usize,
    pub offset_hex: String,
    pub length: usize,
    pub data_hex: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct PatchManifest {
    pub format_version: u32,
    pub mcu: String,
    pub source_version: String,
    pub source_size: usize,
    pub source_sha256: String,
    pub target_version: String,
    pub target_size: usize,
    pub target_sha256: String,
    pub segment_count: usize,
    pub segments: Vec<PatchSegment>,
}

impl PatchManifest {
    /// Charge tous les manifestes de patch embarqués dans le binaire.
    pub fn embedded_all() -> Result<Vec<Self>, PatchError> {
        let raw_manifests = [PATCH_011902_TO_001191, PATCH_001190_TO_001191];
        raw_manifests
            .into_iter()
            .map(|raw| Ok(serde_json::from_str(raw)?))
            .collect()
    }

    /// Recherche un manifeste embarqué correspondant au buffer source via son SHA-256 exact.
    pub fn find_matching_source<'a>(
        manifests: &'a [Self],
        source_bytes: &[u8],
    ) -> Option<&'a Self> {
        manifests.iter().find(|m| {
            source_bytes.len() >= m.source_size
                && sha256_hex(&source_bytes[..m.source_size]) == m.source_sha256
        })
    }

    /// Recherche un manifeste embarqué compatible avec une version firmware (ex: `"V01.19.02"` ou `"011902"`).
    pub fn find_by_source_version<'a>(manifests: &'a [Self], fw_version: &str) -> Option<&'a Self> {
        let compact: String = fw_version.chars().filter(|c| c.is_ascii_digit()).collect();
        manifests.iter().find(|m| m.source_version == compact)
    }

    /// Vérifie l'intégrité structurelle interne du manifeste.
    pub fn validate_structure(&self) -> Result<(), PatchError> {
        for seg in &self.segments {
            let decoded =
                hex::decode(&seg.data_hex).map_err(|source| PatchError::InvalidSegmentHex {
                    offset_hex: seg.offset_hex.clone(),
                    source,
                })?;
            if decoded.len() != seg.length {
                return Err(PatchError::SegmentLengthMismatch {
                    offset_hex: seg.offset_hex.clone(),
                    expected: seg.length,
                    actual: decoded.len(),
                });
            }
        }
        Ok(())
    }

    /// Applique le patch en mémoire avec double contrôle cryptographique SHA-256.
    pub fn apply(&self, source_bytes: &[u8]) -> Result<Vec<u8>, PatchError> {
        if source_bytes.len() < self.source_size {
            return Err(PatchError::SourceSizeMismatch {
                expected: self.source_size,
                actual: source_bytes.len(),
            });
        }

        let source_slice = &source_bytes[..self.source_size];
        let actual_source_hash = sha256_hex(source_slice);
        if actual_source_hash != self.source_sha256 {
            return Err(PatchError::SourceHashMismatch {
                expected: self.source_sha256.clone(),
                actual: actual_source_hash,
            });
        }

        let mut target = source_slice.to_vec();
        target.resize(self.target_size, 0xFF);

        for seg in &self.segments {
            let bytes =
                hex::decode(&seg.data_hex).map_err(|source| PatchError::InvalidSegmentHex {
                    offset_hex: seg.offset_hex.clone(),
                    source,
                })?;
            if bytes.len() != seg.length {
                return Err(PatchError::SegmentLengthMismatch {
                    offset_hex: seg.offset_hex.clone(),
                    expected: seg.length,
                    actual: bytes.len(),
                });
            }
            target[seg.offset..seg.offset + bytes.len()].copy_from_slice(&bytes);
        }

        let actual_target_hash = sha256_hex(&target);
        if actual_target_hash != self.target_sha256 {
            return Err(PatchError::TargetHashMismatch {
                expected: self.target_sha256.clone(),
                actual: actual_target_hash,
            });
        }

        Ok(target)
    }
}

pub fn sha256_hex(data: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(data);
    hex::encode(hasher.finalize())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_manifests_are_valid() {
        let manifests = PatchManifest::embedded_all().expect("embedded JSON manifests must parse");
        assert_eq!(manifests.len(), 2);

        for manifest in &manifests {
            assert_eq!(manifest.format_version, 1);
            assert_eq!(manifest.mcu, "atmega2560");
            assert_eq!(manifest.target_version, "001191");
            assert_eq!(manifest.segment_count, manifest.segments.len());
            manifest
                .validate_structure()
                .expect("all segments must have valid hex and matching lengths");
        }
    }

    #[test]
    fn patch_manifest_validation_and_integrity_rejections() {
        let src = vec![0x11u8; 32];
        let mut expected_tgt = src.clone();
        expected_tgt[4] = 0xAA;
        expected_tgt[5] = 0xBB;

        let valid_manifest = PatchManifest {
            format_version: 1,
            mcu: "atmega2560".into(),
            source_version: "011902".into(),
            source_size: 32,
            source_sha256: sha256_hex(&src),
            target_version: "001191".into(),
            target_size: 32,
            target_sha256: sha256_hex(&expected_tgt),
            segment_count: 1,
            segments: vec![PatchSegment {
                offset: 4,
                offset_hex: "0x00000004".into(),
                length: 2,
                data_hex: "aabb".into(),
            }],
        };

        assert!(valid_manifest.validate_structure().is_ok());
        assert_eq!(valid_manifest.apply(&src).unwrap(), expected_tgt);
        assert!(
            PatchManifest::find_by_source_version(
                std::slice::from_ref(&valid_manifest),
                "V01.19.02"
            )
            .is_some()
        );
        assert!(
            PatchManifest::find_matching_source(std::slice::from_ref(&valid_manifest), &src)
                .is_some()
        );

        // Rejets apply()
        assert!(matches!(
            valid_manifest.apply(&src[..10]),
            Err(PatchError::SourceSizeMismatch { .. })
        ));

        let mut wrong_src = src.clone();
        wrong_src[0] ^= 0xFF;
        assert!(matches!(
            valid_manifest.apply(&wrong_src),
            Err(PatchError::SourceHashMismatch { .. })
        ));

        let mut bad_tgt_hash = valid_manifest.clone();
        bad_tgt_hash.target_sha256 = "0".repeat(64);
        assert!(matches!(
            bad_tgt_hash.apply(&src),
            Err(PatchError::TargetHashMismatch { .. })
        ));

        // Rejets validate_structure() / segments corrompus
        let mut bad_hex = valid_manifest.clone();
        bad_hex.segments[0].data_hex = "zzzz".into();
        assert!(matches!(
            bad_hex.validate_structure(),
            Err(PatchError::InvalidSegmentHex { .. })
        ));
        assert!(matches!(
            bad_hex.apply(&src),
            Err(PatchError::InvalidSegmentHex { .. })
        ));

        let mut bad_len = valid_manifest;
        bad_len.segments[0].length = 4;
        assert!(matches!(
            bad_len.validate_structure(),
            Err(PatchError::SegmentLengthMismatch { .. })
        ));
        assert!(matches!(
            bad_len.apply(&src),
            Err(PatchError::SegmentLengthMismatch { .. })
        ));
    }
}
