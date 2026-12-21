use anyhow::{Result, bail};

/// Hardware and software identifiers queried from the station to compute `UpdateAuth:`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BoardAuthIdentity {
    pub software_version: String,
    pub hardware_version: String,
    pub serial_number: String,
    pub reference: String,
    pub week_year_production: String,
}

/// Computes the Modbus CRC-16 (init `0xFFFF`, reflected polynomial `0xA001`).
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

/// Normalizes a software/hardware version to the `VXX.YY.ZZ` format
/// (e.g. `"011902"` or `"01.19.02"` -> `"V01.19.02"`).
pub fn normalize_version(v: &str) -> String {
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

/// Extracts the compact 6-digit version (e.g. `"V01.19.02"` -> `"011902"`).
pub fn compact_version(v: &str) -> String {
    v.chars().filter(|c| c.is_ascii_digit()).collect()
}

/// Builds the 28-character ASCII permuted authentication key according to the Legrand algorithm.
pub fn build_auth_key(identity: &BoardAuthIdentity) -> Result<String> {
    let sw = normalize_version(&identity.software_version);
    let hw = normalize_version(&identity.hardware_version);
    let prod = identity.week_year_production.trim();
    let sn = identity.serial_number.trim();
    let reference = identity.reference.trim();

    let prod_b = prod.as_bytes();
    let sw_b = sw.as_bytes();
    let sn_b = sn.as_bytes();
    let hw_b = hw.as_bytes();
    let ref_b = reference.as_bytes();

    if prod_b.len() < 5 {
        bail!(
            "{}",
            crate::i18n::msg()
                .auth_prod_invalid
                .replace("{value}", prod)
        );
    }
    if sw_b.len() < 9 {
        bail!(
            "{}",
            crate::i18n::msg().auth_sw_invalid.replace("{value}", &sw)
        );
    }
    if hw_b.len() < 9 {
        bail!(
            "{}",
            crate::i18n::msg().auth_hw_invalid.replace("{value}", &hw)
        );
    }
    if sn_b.len() < 6 {
        bail!(
            "{}",
            crate::i18n::msg().auth_sn_invalid.replace("{value}", sn)
        );
    }
    if ref_b.len() < 6 {
        bail!(
            "{}",
            crate::i18n::msg()
                .auth_ref_invalid
                .replace("{value}", reference)
        );
    }

    let key_bytes = [
        prod_b[0], sw_b[8], sn_b[2], hw_b[8], ref_b[1], prod_b[4], sw_b[1], sn_b[1], hw_b[7],
        ref_b[3], prod_b[1], sw_b[4], sn_b[5], hw_b[1], ref_b[4], prod_b[3], sw_b[2], sn_b[0],
        hw_b[2], ref_b[5], sw_b[5], sn_b[4], hw_b[4], ref_b[2], sw_b[7], sn_b[3], hw_b[5],
        ref_b[0],
    ];

    let key = std::str::from_utf8(&key_bytes)
        .map_err(|_| anyhow::anyhow!("{}", crate::i18n::msg().auth_non_ascii))?;
    Ok(key.to_string())
}

/// Computes the `UpdateAuth:` bootloader session token (Modbus CRC-16 over the hardware identifiers).
pub fn compute_legrand_crc16(identity: &BoardAuthIdentity) -> Result<u16> {
    let key = build_auth_key(identity)?;
    Ok(crc16_modbus(key.as_bytes()))
}

/// Computes the `UpdateAuth:` session token required by the serial protocol to switch
/// to STK500v2 bootloader mode for backup, restore or interoperability purposes.
pub fn compute_update_auth(identity: &BoardAuthIdentity) -> Result<String> {
    let crc = compute_legrand_crc16(identity)?;
    Ok(crc.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_and_compact_versions() {
        assert_eq!(normalize_version("011902"), "V01.19.02");
        assert_eq!(normalize_version("01.19.02"), "V01.19.02");
        assert_eq!(normalize_version("V01.19.02"), "V01.19.02");
        assert_eq!(normalize_version(": V02.01.01 "), "V02.01.01");
        assert_eq!(compact_version("V01.19.02"), "011902");
        assert_eq!(compact_version("V00.11.90"), "001190");
    }

    #[test]
    fn legrand_auth_key_and_crc16_match_python_reference() {
        let id = BoardAuthIdentity {
            software_version: "V01.18.10".into(),
            hardware_version: "V02.01.01".into(),
            serial_number: "123456".into(),
            reference: "058001".into(),
            week_year_production: "12W23".into(),
        };

        let key = build_auth_key(&id).expect("valid identity");
        assert_eq!(key.len(), 28);
        assert_eq!(key, "1031530200216002112185081410");

        let crc = compute_legrand_crc16(&id).expect("valid crc");
        assert_eq!(crc, crc16_modbus(b"1031530200216002112185081410"));
        assert_eq!(compute_update_auth(&id).unwrap(), crc.to_string());
    }

    #[test]
    fn rejects_short_identity_fields() {
        let id = BoardAuthIdentity {
            software_version: "V01.19".into(),
            hardware_version: "V02.01.01".into(),
            serial_number: "123456".into(),
            reference: "058001".into(),
            week_year_production: "12W23".into(),
        };
        assert!(build_auth_key(&id).is_err());
    }
}
