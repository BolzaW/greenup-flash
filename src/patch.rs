use serde::Deserialize;
use sha2::{Digest, Sha256};
use thiserror::Error;

const PATCH_011902_TO_001192: &str = include_str!("../patches/patch_v01_19_02_to_v00_11_92.json");
const PATCH_001191_TO_001192: &str = include_str!("../patches/patch_v00_11_91_to_v00_11_92.json");

#[derive(Debug, Error)]
pub enum PatchError {
    #[error("Invalid JSON manifest: {0}")]
    InvalidManifest(#[from] serde_json::Error),

    #[error("Invalid hexadecimal data in segment {offset_hex}: {source}")]
    InvalidSegmentHex {
        offset_hex: String,
        source: hex::FromHexError,
    },

    #[error("Length mismatch in segment {offset_hex}: expected {expected}, decoded {actual}")]
    SegmentLengthMismatch {
        offset_hex: String,
        expected: usize,
        actual: usize,
    },

    #[error("Unexpected source size: expected {expected} bytes, got {actual} bytes")]
    SourceSizeMismatch { expected: usize, actual: usize },

    #[error("Unrecognized source SHA-256: expected {expected}, computed {actual}")]
    SourceHashMismatch { expected: String, actual: String },

    #[error("Post-patch integrity check failed: expected {expected}, computed {actual}")]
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
    /// Loads all patch manifests embedded in the binary.
    pub fn embedded_all() -> Result<Vec<Self>, PatchError> {
        let raw_manifests = [PATCH_011902_TO_001192, PATCH_001191_TO_001192];
        raw_manifests
            .into_iter()
            .map(|raw| Ok(serde_json::from_str(raw)?))
            .collect()
    }

    /// Looks up an embedded manifest matching the source buffer by its exact SHA-256.
    pub fn find_matching_source<'a>(
        manifests: &'a [Self],
        source_bytes: &[u8],
    ) -> Option<&'a Self> {
        manifests.iter().find(|m| {
            source_bytes.len() >= m.source_size
                && sha256_hex(&source_bytes[..m.source_size]) == m.source_sha256
        })
    }

    /// Looks up an embedded manifest compatible with a firmware version (e.g.: `"V01.19.02"` or `"011902"`).
    pub fn find_by_source_version<'a>(manifests: &'a [Self], fw_version: &str) -> Option<&'a Self> {
        let compact: String = fw_version.chars().filter(|c| c.is_ascii_digit()).collect();
        manifests.iter().find(|m| m.source_version == compact)
    }

    /// Verifies the internal structural integrity of the manifest.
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

    /// Applies the patch in memory with double SHA-256 cryptographic checking.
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
            assert_eq!(manifest.target_version, "001192");
            assert_eq!(manifest.segment_count, manifest.segments.len());
            manifest
                .validate_structure()
                .expect("all segments must have valid hex and matching lengths");
        }

        // Direct patch (011902 -> 001192) and trampoline (001191 -> 001192) must target the exact same binary
        assert_eq!(manifests[0].source_version, "011902");
        assert_eq!(manifests[1].source_version, "001191");
        assert_eq!(manifests[0].target_size, manifests[1].target_size);
        assert_eq!(manifests[0].target_sha256, manifests[1].target_sha256);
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
            target_version: "001192".into(),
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

        // apply() rejections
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

        // validate_structure() rejections / corrupted segments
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
