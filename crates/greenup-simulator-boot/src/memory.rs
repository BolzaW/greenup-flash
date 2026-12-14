use std::path::Path;

use ihex::{Reader, Record};
use sha2::{Digest, Sha256};

/// Taille totale de la Flash de l'ATmega2560 (256 Ko).
pub const FLASH_SIZE: usize = 262_144;
/// Plafond strict d'effacement du bootloader Legrand (240 Ko : `0x00000..0x3BFFF`).
pub const APP_FLASH_LIMIT: usize = 0x3C000;
/// Début de la section bootloader 8 Ko (`BOOTSZ = 00` : `0x3E000..0x3FFFF`).
pub const BOOTLOADER_OFFSET: usize = 0x3E000;
/// Taille d'une page Flash sur ATmega2560.
pub const FLASH_PAGE_BYTES: usize = 256;
/// Taille de l'EEPROM interne de l'ATmega2560 (4 Ko).
pub const EEPROM_SIZE: usize = 4096;

/// Signature matérielle ATmega2560 (`0x1E 0x98 0x01`).
pub const ATMEGA2560_SIGNATURE: [u8; 3] = [0x1E, 0x98, 0x01];

/// Mémoire non volatile simulée de l'ATmega2560 (Flash 256 Ko, EEPROM 4 Ko, fusibles, lock bits).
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
    /// Initialise une mémoire vierge (`0xFF`) dotée d'un stub bootloader non-vide en `0x3E000`
    /// et des fusibles standards d'une carte Green'up ATmega2560 (`LOW=0xFF, HIGH=0xD8, EXT=0xFD`).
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

    /// Installe un marqueur bootloader minimal en `0x3E000` (sans code propriétaire)
    /// pour que l'extraction `0x3E000..0x3FFFF` reflète une zone bootloader présente et protégée.
    pub fn install_default_bootloader_stub(&mut self) {
        let stub: [u8; 16] = [
            0x0C, 0x94, 0x96, 0xF0, // JMP 0x3E12C (vecteur Reset bootloader)
            b'A', b'V', b'R', b'I', b'S', b'P', b'_', b'2', 0x0F, 0x02, 0x0A, 0x00,
        ];
        self.flash[BOOTLOADER_OFFSET..BOOTLOADER_OFFSET + stub.len()].copy_from_slice(&stub);
    }

    /// Charge un fichier Intel HEX arbitraire (applicatif, bootloader, ou image combinée) dans la Flash.
    pub fn load_ihex_str(&mut self, content: &str) -> Result<usize, String> {
        let mut base_addr: usize = 0;
        let mut loaded_bytes = 0usize;

        for item in Reader::new(content) {
            let record = item.map_err(|e| format!("Enregistrement Intel HEX invalide: {e}"))?;
            match record {
                Record::Data { offset, value } => {
                    let abs = base_addr + usize::from(offset);
                    if abs + value.len() > FLASH_SIZE {
                        return Err(format!(
                            "Données Intel HEX hors plage ATmega2560: 0x{:X}..0x{:X}",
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

    /// Charge un fichier `.hex` depuis le disque dans la Flash.
    pub fn load_ihex_file(&mut self, path: &Path) -> Result<usize, String> {
        let content = std::fs::read_to_string(path)
            .map_err(|e| format!("Lecture impossible de {}: {e}", path.display()))?;
        self.load_ihex_str(&content)
    }

    /// Remplace la zone applicative (`0x00000..0x3BFFF`) par le binaire fourni.
    pub fn load_app_bytes(&mut self, bytes: &[u8]) -> Result<(), String> {
        if bytes.len() > BOOTLOADER_OFFSET {
            return Err(format!(
                "Image applicative trop grande ({} > {})",
                bytes.len(),
                BOOTLOADER_OFFSET
            ));
        }
        self.erase_application_flash();
        self.flash[..bytes.len()].copy_from_slice(bytes);
        Ok(())
    }

    /// Efface intégralement la zone applicative autorisée (`0x00000..0x3BFFF`).
    pub fn erase_application_flash(&mut self) {
        self.flash[..APP_FLASH_LIMIT].fill(0xFF);
    }

    /// Efface une page de 256 octets si elle reste strictement sous le plafond `0x3C000`.
    pub fn erase_page(&mut self, page_addr: usize) -> bool {
        let aligned = page_addr & !(FLASH_PAGE_BYTES - 1);
        if aligned >= APP_FLASH_LIMIT {
            return false;
        }
        let end = (aligned + FLASH_PAGE_BYTES).min(APP_FLASH_LIMIT);
        self.flash[aligned..end].fill(0xFF);
        true
    }

    /// Programme des octets en Flash en respectant la protection bootloader (`>= 0x3E000`)
    /// et le comportement physique NOR (`&=`, les bits ne peuvent passer que de 1 à 0 sans effacement).
    pub fn write_flash_nor(&mut self, start_addr: usize, data: &[u8]) {
        for (i, &b) in data.iter().enumerate() {
            let addr = start_addr + i;
            if addr < BOOTLOADER_OFFSET {
                self.flash[addr] &= b;
            }
        }
    }

    /// Lit `len` octets de Flash depuis `addr` (avec bouclage 256 Ko sur 18 bits).
    pub fn read_flash(&self, addr: usize, len: usize) -> Vec<u8> {
        let mut out = Vec::with_capacity(len);
        for i in 0..len {
            out.push(self.flash[(addr + i) % FLASH_SIZE]);
        }
        out
    }

    /// Retourne `true` si la Flash applicative contient un vecteur Reset non vierge en `0x0000`.
    pub fn has_valid_reset_vector(&self) -> bool {
        !(self.flash[0] == 0xFF && self.flash[1] == 0xFF)
    }

    /// Extrait l'image applicative utile (`< 0x3E000`, `0xFF` de fin retirés).
    pub fn trimmed_app_bytes(&self) -> &[u8] {
        let mut end = BOOTLOADER_OFFSET;
        while end > 0 && self.flash[end - 1] == 0xFF {
            end -= 1;
        }
        &self.flash[..end]
    }

    /// Calcule le SHA-256 hexadécimal de l'image applicative utile (sans le bootloader).
    pub fn app_sha256_hex(&self) -> String {
        sha256_hex(self.trimmed_app_bytes())
    }

    /// Calcule le SHA-256 hexadécimal de la région bootloader (`0x3E000..0x3FFFF`).
    pub fn bootloader_sha256_hex(&self) -> String {
        sha256_hex(&self.flash[BOOTLOADER_OFFSET..])
    }

    /// Construit une image applicative AVR synthétique valide pour les tests CI sans binaire propriétaire.
    ///
    /// Inclut un vecteur `JMP` ATmega2560 (`0x940C`) et les marqueurs vitaux contrôlés par `greenup-flash`
    /// (`UpdateCodeOK`, `RaspberryPiModeOK`, `State:`).
    pub fn build_synthetic_app_image(size: usize, version_tag: &str, fill: u8) -> Vec<u8> {
        let actual_size = size.clamp(81_920, APP_FLASH_LIMIT);
        let mut fw = vec![fill; actual_size];
        // Vecteur Reset ATmega2560 : JMP 0x01D52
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

        // Sans effacement, écrire 0xFF ne remet pas les bits à 1 (0xAA & 0x0F = 0x0A)
        mem.write_flash_nor(0x100, &[0x0F, 0xFF]);
        assert_eq!(mem.read_flash(0x100, 2), vec![0x0A, 0x55]);

        assert!(mem.erase_page(0x100));
        assert_eq!(mem.read_flash(0x100, 2), vec![0xFF, 0xFF]);
    }
}
