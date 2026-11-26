use std::path::Path;

use anyhow::{Context, Result, bail};
use ihex::{Reader, Record};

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

/// Encode un buffer binaire linéaire au format Intel HEX (supportant > 64 Ko pour ATmega2560).
pub fn encode_intel_hex(data: &[u8]) -> Result<String> {
    let mut records: Vec<Record> = Vec::new();
    let mut current_upper: Option<u16> = None;

    for (chunk_idx, chunk) in data.chunks(16).enumerate() {
        let addr = chunk_idx * 16;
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
