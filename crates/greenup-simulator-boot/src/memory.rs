use std::path::Path;

use ihex::{Reader, Record};
use sha2::{Digest, Sha256};

/// Total Flash size of the ATmega2560 (256 KB).
pub const FLASH_SIZE: usize = 262_144;
/// Strict erase ceiling of the Legrand bootloader (240 KB: `0x00000..0x3BFFF`).
pub const APP_FLASH_LIMIT: usize = 0x3C000;
/// Start of the 8 KB bootloader section (`BOOTSZ = 00` : `0x3E000..0x3FFFF`).
pub const BOOTLOADER_OFFSET: usize = 0x3E000;
/// Size of a Flash page on the ATmega2560.
pub const FLASH_PAGE_BYTES: usize = 256;
/// Size of the ATmega2560 internal EEPROM (4 KB).
pub const EEPROM_SIZE: usize = 4096;

/// ATmega2560 hardware signature (`0x1E 0x98 0x01`).
pub const ATMEGA2560_SIGNATURE: [u8; 3] = [0x1E, 0x98, 0x01];

/// Simulated non-volatile memory of the ATmega2560 (256 KB Flash, 4 KB EEPROM, fuses, lock bits).
#[derive(Debug, Clone)]
pub struct SimMemory {
    pub flash: Vec<u8>,
    pub eeprom: Vec<u8>,
    pub low_fuse: u8,
    pub high_fuse: u8,
    pub ext_fuse: u8,
    pub lock_bits: u8,
}

impl Default for SimMemory {
    fn default() -> Self {
        Self::new()
    }
}

impl SimMemory {
    /// Initializes blank memory (`0xFF`) with a non-empty bootloader stub at `0x3E000`
    /// and the standard fuses of a Green'up ATmega2560 board (`LOW=0xFF, HIGH=0xD8, EXT=0xFD`).
    pub fn new() -> Self {
        let mut mem = Self {
            flash: vec![0xFF; FLASH_SIZE],
            eeprom: vec![0xFF; EEPROM_SIZE],
            low_fuse: 0xFF,
            high_fuse: 0xD8,
            ext_fuse: 0xFD,
            lock_bits: 0xCF,
        };
        mem.install_default_bootloader_stub();
        mem
    }

    /// Installs a minimal bootloader marker at `0x3E000` (no proprietary code)
    /// so that extracting `0x3E000..0x3FFFF` reflects a present, protected bootloader area.
    pub fn install_default_bootloader_stub(&mut self) {
        let stub: [u8; 16] = [
            0x0D, 0x94, 0x96,
            0xF0, // JMP 0x3E12C (bootloader Reset vector, bit 16 set in 0x940D)
            b'A', b'V', b'R', b'I', b'S', b'P', b'_', b'2', 0x0F, 0x02, 0x0A, 0x00,
        ];
        self.flash[BOOTLOADER_OFFSET..BOOTLOADER_OFFSET + stub.len()].copy_from_slice(&stub);
    }

    /// Writes the 33-byte Legrand board identity block into internal EEPROM (`0x0000..=0x0020`).
    ///
    /// Layout:
    /// - `0x00..0x06` + NUL: `Reference` (6 ASCII digits)
    /// - `0x07..0x0D` + NUL: `SerialNumber` (6 ASCII digits)
    /// - `0x0E..0x14` + NUL: `SoftwareVersion` (6 ASCII digits, e.g. `"011902"`)
    /// - `0x15..0x1B` + NUL: `HardwareVersion` (6 ASCII digits, e.g. `"020101"`)
    /// - `0x1C..0x20` + NUL: `WeekYearProduction` (4 ASCII digits, e.g. `"1223"`)
    pub fn write_eeprom_identity(
        &mut self,
        reference: &str,
        serial_number: &str,
        software_version: &str,
        hardware_version: &str,
        week_year_production: &str,
    ) {
        let write_digits = |dst: &mut [u8], src: &str, expected_len: usize| {
            let digits: Vec<u8> = src.bytes().filter(|b| b.is_ascii_digit()).collect();
            if digits.len() == expected_len {
                dst[..expected_len].copy_from_slice(&digits);
                dst[expected_len] = 0x00;
            }
        };
        write_digits(&mut self.eeprom[0x00..0x07], reference, 6);
        write_digits(&mut self.eeprom[0x07..0x0E], serial_number, 6);
        write_digits(&mut self.eeprom[0x0E..0x15], software_version, 6);
        write_digits(&mut self.eeprom[0x15..0x1C], hardware_version, 6);
        write_digits(&mut self.eeprom[0x1C..0x21], week_year_production, 4);
    }

    /// Writes only the 6-digit `SoftwareVersion` field into EEPROM (`0x0E..0x15`),
    /// matching `eeprom_put_blob7(EEAddrFWVersion, SoftwareVersion)` in `board_setup.cpp:353`.
    pub fn write_eeprom_software_version(&mut self, software_version: &str) {
        let digits: Vec<u8> = software_version
            .bytes()
            .filter(|b| b.is_ascii_digit())
            .collect();
        if digits.len() == 6 {
            self.eeprom[0x0E..0x14].copy_from_slice(&digits);
            self.eeprom[0x14] = 0x00;
        }
    }

    /// Reads `(reference, serial_number, hardware_version, week_year_production)` from EEPROM
    /// (`0x00..=0x20`) applying the same sanitization as `board_setup.cpp:352-385`.
    pub fn read_eeprom_identity_sanitized(&self) -> (String, String, String, String) {
        let sanitize_digits = |slice: &[u8]| -> Vec<u8> {
            slice
                .iter()
                .map(|&b| if b.is_ascii_digit() { b } else { b'0' })
                .collect()
        };

        let mut reference = sanitize_digits(&self.eeprom[0x00..0x06]);
        let serial_number = sanitize_digits(&self.eeprom[0x07..0x0D]);
        let hardware_version = sanitize_digits(&self.eeprom[0x15..0x1B]);
        let week_year = sanitize_digits(&self.eeprom[0x1C..0x20]);

        reference[0] = b'0';
        reference[1] = b'5';
        if hardware_version[0] == b'0'
            && (hardware_version[1] == b'1' || hardware_version[1] == b'2')
            && hardware_version[2] == b'0'
            && hardware_version[3] == b'0'
            && hardware_version[4] == b'0'
            && hardware_version[5] <= b'3'
        {
            reference[2] = b'9';
        }
        reference[3] = b'0';

        let hw_str = format!(
            "V{}{}.{}{}.{}{}",
            hardware_version[0] as char,
            hardware_version[1] as char,
            hardware_version[2] as char,
            hardware_version[3] as char,
            hardware_version[4] as char,
            hardware_version[5] as char,
        );
        let wy_str = format!(
            "{}{}W{}{}",
            week_year[0] as char, week_year[1] as char, week_year[2] as char, week_year[3] as char,
        );

        (
            String::from_utf8(reference).unwrap(),
            String::from_utf8(serial_number).unwrap(),
            hw_str,
            wy_str,
        )
    }

    /// Erases the entire internal EEPROM back to `0xFF` (simulates a wiped/blank EEPROM).
    pub fn erase_eeprom(&mut self) {
        self.eeprom.fill(0xFF);
    }

    /// Loads an arbitrary Intel HEX file (application, bootloader, or combined image) into Flash.
    pub fn load_ihex_str(&mut self, content: &str) -> Result<usize, String> {
        let mut base_addr: usize = 0;
        let mut loaded_bytes = 0usize;

        for item in Reader::new(content) {
            let record = item.map_err(|e| format!("Invalid Intel HEX record: {e}"))?;
            match record {
                Record::Data { offset, value } => {
                    let abs = base_addr + usize::from(offset);
                    if abs + value.len() > FLASH_SIZE {
                        return Err(format!(
                            "Intel HEX data outside ATmega2560 range: 0x{:X}..0x{:X}",
                            abs,
                            abs + value.len()
                        ));
                    }
                    self.flash[abs..abs + value.len()].copy_from_slice(&value);
                    loaded_bytes += value.len();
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
        Ok(loaded_bytes)
    }

    /// Loads a `.hex` file from disk into Flash.
    pub fn load_ihex_file(&mut self, path: &Path) -> Result<usize, String> {
        let content = std::fs::read_to_string(path)
            .map_err(|e| format!("Cannot read {}: {e}", path.display()))?;
        self.load_ihex_str(&content)
    }

    /// Replaces the non-bootloader Flash area (`0x00000..0x3DFFF`) with the provided binary,
    /// clearing any stale bytes in `0x3C000..0x3DFFF` as well.
    pub fn load_app_bytes(&mut self, bytes: &[u8]) -> Result<(), String> {
        if bytes.len() > BOOTLOADER_OFFSET {
            return Err(format!(
                "Application image too large ({} > {})",
                bytes.len(),
                BOOTLOADER_OFFSET
            ));
        }
        self.flash[..BOOTLOADER_OFFSET].fill(0xFF);
        self.flash[..bytes.len()].copy_from_slice(bytes);
        Ok(())
    }

    /// Returns `true` if the 8 KB NOP-slide gap (`0x3C000..0x3DFFF`) is completely blank (`0xFF`),
    /// allowing `asm("jmp 0x3C000")` to slide cleanly into the bootloader at `0x3E000`.
    pub fn has_clean_jmp_slide(&self) -> bool {
        self.flash[APP_FLASH_LIMIT..BOOTLOADER_OFFSET]
            .iter()
            .all(|&b| b == 0xFF)
    }

    /// Fully erases the permitted application area (`0x00000..0x3BFFF`).
    pub fn erase_application_flash(&mut self) {
        self.flash[..APP_FLASH_LIMIT].fill(0xFF);
    }

    /// Erases a 256-byte page if it stays strictly below the `0x3C000` ceiling.
    pub fn erase_page(&mut self, page_addr: usize) -> bool {
        let aligned = page_addr & !(FLASH_PAGE_BYTES - 1);
        if aligned >= APP_FLASH_LIMIT {
            return false;
        }
        let end = (aligned + FLASH_PAGE_BYTES).min(APP_FLASH_LIMIT);
        self.flash[aligned..end].fill(0xFF);
        true
    }

    /// Programs bytes into Flash while honoring bootloader protection (`>= 0x3E000`)
    /// and physical NOR behavior (`&=`, bits can only go from 1 to 0 without an erase).
    pub fn write_flash_nor(&mut self, start_addr: usize, data: &[u8]) {
        for (i, &b) in data.iter().enumerate() {
            let addr = start_addr + i;
            if addr < BOOTLOADER_OFFSET {
                self.flash[addr] &= b;
            }
        }
    }

    /// Reads `len` bytes of Flash from `addr` (with 256 KB wrap-around on 18 bits).
    pub fn read_flash(&self, addr: usize, len: usize) -> Vec<u8> {
        let mut out = Vec::with_capacity(len);
        for i in 0..len {
            out.push(self.flash[(addr + i) % FLASH_SIZE]);
        }
        out
    }

    /// Returns `true` if the application Flash contains a non-blank Reset vector at `0x0000`.
    pub fn has_valid_reset_vector(&self) -> bool {
        !(self.flash[0] == 0xFF && self.flash[1] == 0xFF)
    }

    /// Extracts the useful application image (`< 0x3E000`, trailing `0xFF` stripped).
    pub fn trimmed_app_bytes(&self) -> &[u8] {
        let mut end = BOOTLOADER_OFFSET;
        while end > 0 && self.flash[end - 1] == 0xFF {
            end -= 1;
        }
        &self.flash[..end]
    }

    /// Computes the hexadecimal SHA-256 of the useful application image (excluding the bootloader).
    pub fn app_sha256_hex(&self) -> String {
        sha256_hex(self.trimmed_app_bytes())
    }

    /// Computes the hexadecimal SHA-256 of the bootloader region (`0x3E000..0x3FFFF`).
    pub fn bootloader_sha256_hex(&self) -> String {
        sha256_hex(&self.flash[BOOTLOADER_OFFSET..])
    }

    /// Builds a valid synthetic AVR application image for CI tests without a proprietary binary.
    ///
    /// Includes an ATmega2560 `JMP` vector (`0x940C`) and the vital markers checked by `greenup-flash`
    /// (`UpdateCodeOK`, `RaspberryPiModeOK`, `State:`).
    pub fn build_synthetic_app_image(size: usize, version_tag: &str, fill: u8) -> Vec<u8> {
        let actual_size = size.clamp(81_920, APP_FLASH_LIMIT);
        let mut fw = vec![fill; actual_size];
        // ATmega2560 Reset vector: JMP 0x01D52
        fw[0] = 0x0C;
        fw[1] = 0x94;
        fw[2] = 0xA9;
        fw[3] = 0x0E;
        fw[0x400..0x40C].copy_from_slice(b"UpdateCodeOK");
        fw[0x800..0x811].copy_from_slice(b"RaspberryPiModeOK");
        fw[0xC00..0xC06].copy_from_slice(b"State:");
        let tag_bytes = version_tag.as_bytes();
        let copy_len = tag_bytes.len().min(32);
        fw[0x1000..0x1000 + copy_len].copy_from_slice(&tag_bytes[..copy_len]);
        fw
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
    fn memory_protects_bootloader_from_erase_and_write() {
        let mut mem = SimMemory::new();
        let boot_sha_before = mem.bootloader_sha256_hex();

        mem.load_app_bytes(&[0x0C, 0x94, 0x00, 0x01]).unwrap();
        assert!(mem.has_valid_reset_vector());

        assert!(mem.erase_page(0x0000));
        assert!(!mem.erase_page(APP_FLASH_LIMIT));
        assert!(!mem.erase_page(BOOTLOADER_OFFSET));

        mem.write_flash_nor(BOOTLOADER_OFFSET, &[0x00; 32]);
        assert_eq!(mem.bootloader_sha256_hex(), boot_sha_before);
    }

    #[test]
    fn nor_write_semantics_match_avr_flash() {
        let mut mem = SimMemory::new();
        mem.write_flash_nor(0x100, &[0xAA, 0x55]);
        assert_eq!(mem.read_flash(0x100, 2), vec![0xAA, 0x55]);

        // Without an erase, writing 0xFF does not set bits back to 1 (0xAA & 0x0F = 0x0A)
        mem.write_flash_nor(0x100, &[0x0F, 0xFF]);
        assert_eq!(mem.read_flash(0x100, 2), vec![0x0A, 0x55]);

        assert!(mem.erase_page(0x100));
        assert_eq!(mem.read_flash(0x100, 2), vec![0xFF, 0xFF]);
    }
}
