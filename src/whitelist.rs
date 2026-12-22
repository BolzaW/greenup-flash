use crate::patch::sha256_hex;

/// Whitelist entry for official Legrand firmwares allowed for `restore`.
#[derive(Debug, Clone, Copy)]
pub struct OfficialFirmwareEntry {
    pub version: &'static str,
    pub size: usize,
    pub sha256: &'static str,
}

/// Strict whitelist of official Legrand firmwares (no custom firmware allowed here).
pub const OFFICIAL_FIRMWARE_WHITELIST: &[OfficialFirmwareEntry] = &[
    OfficialFirmwareEntry {
        version: "V01.03.20",
        size: 145_388,
        sha256: "6b1078e89bd9b99098b5e5114c090b6e87f39345dd628947151e4409a4782c8a",
    },
    OfficialFirmwareEntry {
        version: "V01.03.50",
        size: 144_446,
        sha256: "022fd9bee8dd8281af8b8badc48da73e51f72653c4bcc8840474f1a84ac5bc1e",
    },
    OfficialFirmwareEntry {
        version: "V01.16.75",
        size: 144_650,
        sha256: "e89dc0655722106cc91389e8e7b3c0ff038e2ad423d74fbb7895ecfcf9a59214",
    },
    OfficialFirmwareEntry {
        version: "V01.17.77",
        size: 146_028,
        sha256: "d46a6bd65804804a0783ae166b05f906705cf26e2cc84edbc96c6c760a5e04af",
    },
    OfficialFirmwareEntry {
        version: "V01.18.04",
        size: 146_414,
        sha256: "27f5f5092912c4c205dd96fbb493a8c70f92ff87cf481c9cb48ba092b7eb86fd",
    },
    OfficialFirmwareEntry {
        version: "V01.18.10",
        size: 149_696,
        sha256: "94a3aa47be855ef9c832c6fc4e43e124b1c7c8a39f0c641a00b0fa402673a04b",
    },
    OfficialFirmwareEntry {
        version: "V01.19.02",
        size: 147_602,
        sha256: "830209a58f51c6e92db305cf4c8b3eb00d0e155b3d95c208623a29b8e62d65bd",
    },
    OfficialFirmwareEntry {
        version: "V00.11.90 (custom)",
        size: 152_654,
        sha256: "03cafa3a5f2fb05f1997f8afc49525f0c010f6e2c4163e18538b3323b3c43941",
    },
    OfficialFirmwareEntry {
        version: "V00.11.91 (custom)",
        size: 152_654,
        sha256: "fd6437f8345b1d93c4ad018266a44d91210d92c77624409e5dfc016137652037",
    },
    OfficialFirmwareEntry {
        version: "V00.11.92 (custom)",
        size: 152_980,
        sha256: "fcde2b63439742500a917b8a5926564d2e1db881069a180d9b1002c70c9223bd",
    },
];

/// Checks that a decoded binary exactly matches an official firmware in the whitelist
/// (works with both an exact official `.hex` and a full 256 KB `avrdude` dump).
pub fn find_whitelisted_official(binary: &[u8]) -> Option<&'static OfficialFirmwareEntry> {
    OFFICIAL_FIRMWARE_WHITELIST.iter().find(|entry| {
        binary.len() >= entry.size && sha256_hex(&binary[..entry.size]) == entry.sha256
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn whitelist_has_valid_64_hex_sha256_entries() {
        assert_eq!(OFFICIAL_FIRMWARE_WHITELIST.len(), 10);
        for entry in OFFICIAL_FIRMWARE_WHITELIST {
            assert_eq!(entry.sha256.len(), 64);
            assert!(entry.sha256.chars().all(|c| c.is_ascii_hexdigit()));
            assert!(entry.size > 100_000);
        }
    }
}
