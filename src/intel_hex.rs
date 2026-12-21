use std::path::Path;

use anyhow::{Context, Result, bail};
use ihex::{Reader, Record};

/// Start of the 8 KB bootloader section on ATmega2560 (`BOOTSZ=00`, 4096 words = 8192 bytes).
pub const ATMEGA2560_BOOTLOADER_OFFSET: usize = 0x3E000;

/// Decodes an Intel HEX file into linear memory initialized to `0xFF`.
pub fn read_intel_hex_file(path: &Path) -> Result<Vec<u8>> {
    let content = std::fs::read_to_string(path).with_context(|| {
        crate::i18n::msg()
            .ihex_read_fail
            .replace("{path}", &path.display().to_string())
    })?;
    decode_intel_hex(&content)
}

/// Decodes Intel HEX text content into a linear buffer initialized to `0xFF`.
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
        bail!("{}", crate::i18n::msg().ihex_no_data);
    }

    let mut buffer = vec![0xFF; max_end];
    for (addr, data) in chunks {
        buffer[addr..addr + data.len()].copy_from_slice(&data);
    }
    Ok(buffer)
}

/// Discards the bootloader area (`>= 0x3E000`), then strips all trailing blank `0xFF` bytes
/// to obtain only the useful application image.
pub fn strip_bootloader_and_trim_ff(flash: &[u8]) -> &[u8] {
    let app_limit = flash.len().min(ATMEGA2560_BOOTLOADER_OFFSET);
    let mut end = app_limit;
    while end > 0 && flash[end - 1] == 0xFF {
        end -= 1;
    }
    &flash[..end]
}

/// Extracts the bootloader section (`0x3E000..`) from a full ATmega2560 dump.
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

/// Encodes a linear binary buffer to Intel HEX format starting at address `0x00000`.
pub fn encode_intel_hex(data: &[u8]) -> Result<String> {
    encode_intel_hex_at(0, data)
}

/// Encodes a linear binary buffer to Intel HEX format from an arbitrary base address
/// (supports > 64 KB for the ATmega2560, e.g. `0x3E000` for the bootloader).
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
        .with_context(|| crate::i18n::msg().ihex_encode_fail.clone())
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
