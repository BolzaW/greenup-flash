use std::path::{Path, PathBuf};

use anyhow::{Result, bail};

pub const ATMEGA2560_PART: &str = "m2560";
pub const STK500V2_PROGRAMMER: &str = "wiring";
pub const BOOTLOADER_BAUD: u32 = 115_200;

/// Localise l'exécutable `avrdude` (chemin explicite, dossier courant de l'exécutable, ou `PATH`).
pub fn resolve_avrdude_binary(explicit_path: Option<&Path>) -> Result<PathBuf> {
    if let Some(path) = explicit_path {
        if path.is_file() {
            return Ok(path.to_path_buf());
        }
        bail!(
            "Exécutable avrdude introuvable au chemin spécifié : {}",
            path.display()
        );
    }

    let bin_name = if cfg!(windows) {
        "avrdude.exe"
    } else {
        "avrdude"
    };

    if let Ok(exe_path) = std::env::current_exe()
        && let Some(exe_dir) = exe_path.parent()
    {
        let sibling = exe_dir.join(bin_name);
        if sibling.is_file() {
            return Ok(sibling);
        }
    }

    Ok(PathBuf::from(bin_name))
}
