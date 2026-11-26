use std::path::Path;

use anyhow::{Context, Result, bail};
use ihex::{Reader, Record};

/// Début de la section bootloader 8 Ko sur ATmega2560 (`BOOTSZ=00`, 4096 mots = 8192 octets).
pub const ATMEGA2560_BOOTLOADER_OFFSET: usize = 0x3E000;

/// Décode un fichier Intel HEX en mémoire linéaire initialisée à `0xFF`.
pub fn read_intel_hex_file(path: &Path) -> Result<Vec<u8>> {
    let content = std::fs::read_to_string(path).with_context(|| {
        format!(
            "Impossible de lire le fichier Intel HEX : {}",
            path.display()
        )
    })?;
    decode_intel_hex(&content)
}

/// Décode le contenu texte Intel HEX en buffer linéaire initialisé à `0xFF`.
pub fn decode_intel_hex(content: &str) -> Result<Vec<u8>> {
    let mut base_addr: usize = 0;
    let mut max_end: usize = 0;
    let mut chunks: Vec<(usize, Vec<u8>)> = Vec::new();

    for item in Reader::new(content) {
        let record = item.context("Enregistrement Intel HEX invalide")?;
        match record {
            Record::Data { offset, value } => {
                let abs = base_addr + usize::from(offset);
                let end = abs + value.len();
                if end > max_end {
                    max_end = end;
                }
                chunks.push((abs, value));
            }
            Record::ExtendedSegmentAddress(seg) => {
                base_addr = usize::from(seg) << 4;
            }
            Record::ExtendedLinearAddress(ela) => {
                base_addr = usize::from(ela) << 16;
            }
            Record::EndOfFile => break,
            Record::StartSegmentAddress { .. } | Record::StartLinearAddress(_) => {}
        }
    }

    if chunks.is_empty() {
        bail!("Aucune donnée trouvée dans le fichier Intel HEX");
    }

    let mut buffer = vec![0xFF; max_end];
    for (addr, data) in chunks {
        buffer[addr..addr + data.len()].copy_from_slice(&data);
    }
    Ok(buffer)
}

/// Écarte la zone bootloader (`>= 0x3E000`) puis supprime tous les octets vierges `0xFF` de fin
/// afin d'obtenir uniquement l'image applicative utile.
pub fn strip_bootloader_and_trim_ff(flash: &[u8]) -> &[u8] {
    let app_limit = flash.len().min(ATMEGA2560_BOOTLOADER_OFFSET);
    let mut end = app_limit;
    while end > 0 && flash[end - 1] == 0xFF {
        end -= 1;
    }
    &flash[..end]
}

/// Extrait la section bootloader (`0x3E000..`) depuis un dump complet ATmega2560.
pub fn extract_bootloader_region(flash: &[u8]) -> Option<&[u8]> {
    if flash.len() <= ATMEGA2560_BOOTLOADER_OFFSET {
        return None;
    }
    let boot = &flash[ATMEGA2560_BOOTLOADER_OFFSET..];
    if boot.iter().all(|&b| b == 0xFF) {
        return None;
    }
    Some(boot)
}

/// Encode un buffer binaire linéaire au format Intel HEX à partir de l'adresse `0x00000`.
pub fn encode_intel_hex(data: &[u8]) -> Result<String> {
    encode_intel_hex_at(0, data)
}

/// Encode un buffer binaire linéaire au format Intel HEX à partir d'une adresse de base arbitraire
/// (supporte > 64 Ko pour l'ATmega2560, par ex. `0x3E000` pour le bootloader).
pub fn encode_intel_hex_at(base_addr: usize, data: &[u8]) -> Result<String> {
    let mut records: Vec<Record> = Vec::new();
    let mut current_upper: Option<u16> = None;

    for (chunk_idx, chunk) in data.chunks(16).enumerate() {
        let addr = base_addr + chunk_idx * 16;
        let upper = ((addr >> 16) & 0xFFFF) as u16;
        let offset = (addr & 0xFFFF) as u16;

        if current_upper != Some(upper) {
            records.push(Record::ExtendedLinearAddress(upper));
            current_upper = Some(upper);
        }

        records.push(Record::Data {
            offset,
            value: chunk.to_vec(),
        });
    }

    records.push(Record::EndOfFile);
    ihex::create_object_file_representation(&records)
        .context("Échec de génération de la représentation Intel HEX")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_bootloader_and_trailing_ff() {
        let mut flash = vec![0xFF; 262_144];
        flash[0] = 0x0C;
        flash[1] = 0x94;
        flash[100] = 0x42;
        // Simulated bootloader bytes at 0x3E000
        flash[ATMEGA2560_BOOTLOADER_OFFSET] = 0xAA;
        flash[ATMEGA2560_BOOTLOADER_OFFSET + 1] = 0x55;

        let app = strip_bootloader_and_trim_ff(&flash);
        assert_eq!(app.len(), 101);
        assert_eq!(app[0], 0x0C);
        assert_eq!(app[100], 0x42);

        let boot = extract_bootloader_region(&flash).expect("bootloader must be extracted");
        assert_eq!(boot.len(), 8192);
        assert_eq!(boot[0], 0xAA);
        assert_eq!(boot[1], 0x55);
    }

    #[test]
    fn encodes_bootloader_at_0x3e000_and_roundtrips() {
        let boot_bytes = vec![0xDE, 0xAD, 0xBE, 0xEF];
        let hex_str = encode_intel_hex_at(ATMEGA2560_BOOTLOADER_OFFSET, &boot_bytes).unwrap();
        let decoded = decode_intel_hex(&hex_str).unwrap();
        assert_eq!(decoded.len(), ATMEGA2560_BOOTLOADER_OFFSET + 4);
        assert_eq!(
            &decoded[ATMEGA2560_BOOTLOADER_OFFSET..],
            boot_bytes.as_slice()
        );
    }
}
