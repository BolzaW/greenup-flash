use std::io::IsTerminal;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use clap::CommandFactory;
use dialoguer::theme::ColorfulTheme;
use dialoguer::{Confirm, Input, Select};

use crate::cli::Cli;
use crate::commands::{
    DEFAULT_BACKUPS_DIR, run_backup, run_flash, run_info, run_patch_only, run_restore,
};
use crate::patch::PatchManifest;
use crate::serial_client::list_serial_ports;

/// Démarre l'assistant interactif à choix multiples (style Clonezilla).
pub fn run(manifests: &[PatchManifest]) -> Result<()> {
    if !std::io::stdin().is_terminal() {
        let mut cmd = Cli::command();
        cmd.print_help()?;
        println!();
        return Ok(());
    }

    let theme = ColorfulTheme::default();

    print_banner(manifests);

    loop {
        println!();
        let choices = [
            "Mettre à jour / Patcher ma borne (Recommandé)",
            "Diagnostiquer ma borne (info)",
            "Sauvegarder le firmware actuel (backup)",
            "Restaurer une sauvegarde existante (restore)",
            "Patcher un fichier .hex hors-ligne (patch-only)",
            "Quitter",
        ];

        let selection = Select::with_theme(&theme)
            .with_prompt("Que souhaitez-vous faire ? (flèches ↑/↓ puis Entrée)")
            .items(&choices)
            .default(0)
            .interact()
            .context("Sélection annulée")?;

        println!();
        let outcome: Result<()> = match selection {
            0 => wizard_flash(&theme, manifests),
            1 => wizard_info(&theme, manifests),
            2 => wizard_backup(&theme),
            3 => wizard_restore(&theme),
            4 => wizard_patch_only(&theme, manifests),
            _ => {
                println!("À bientôt !");
                return Ok(());
            }
        };

        if let Err(err) = outcome {
            eprintln!("\n[!] Erreur : {err:#}");
        }

        println!();
        let _: String = Input::with_theme(&theme)
            .with_prompt("Appuyez sur Entrée pour revenir au menu principal")
            .allow_empty(true)
            .interact_text()
            .unwrap_or_default();
    }
}

fn print_banner(manifests: &[PatchManifest]) {
    println!("==============================================================");
    println!(
        "  ⚡ greenup-flash v{} — Assistant interactif",
        env!("CARGO_PKG_VERSION")
    );
    println!("==============================================================");
    println!("  Patchs embarqués :");
    for m in manifests {
        println!(
            "    • {} : V{} -> V{} ({} segments)",
            m.mcu, m.source_version, m.target_version, m.segment_count
        );
    }
    println!();
    println!("  ⚠️  SÉCURITÉ : Débranchez TOUT véhicule de la borne");
    println!("     avant toute lecture ou mise à jour firmware (State:A).");
    println!("==============================================================");
}

fn wizard_info(theme: &ColorfulTheme, manifests: &[PatchManifest]) -> Result<()> {
    let Some(port) = prompt_serial_port(theme)? else {
        return Ok(());
    };
    run_info(Some(&port), manifests)
}

fn wizard_backup(theme: &ColorfulTheme) -> Result<()> {
    let Some(port) = prompt_serial_port(theme)? else {
        return Ok(());
    };
    let confirmed = Confirm::with_theme(theme)
        .with_prompt(format!(
            "Lancer la sauvegarde de la Flash sur '{port}' dans ./{DEFAULT_BACKUPS_DIR}/ ?"
        ))
        .default(true)
        .interact()?;
    if !confirmed {
        println!("Opération annulée.");
        return Ok(());
    }
    let _ = run_backup(Some(&port), None, None)?;
    Ok(())
}

fn wizard_flash(theme: &ColorfulTheme, manifests: &[PatchManifest]) -> Result<()> {
    let Some(port) = prompt_serial_port(theme)? else {
        return Ok(());
    };

    let use_existing_hex = Confirm::with_theme(theme)
        .with_prompt(
            "Utiliser un fichier .hex d'origine existant (nécessaire si la borne est déjà patchée) ?",
        )
        .default(false)
        .interact()?;

    let input_hex = if use_existing_hex {
        match prompt_hex_file(theme, "Sélectionnez le fichier .hex d'origine")? {
            Some(path) => Some(path),
            None => return Ok(()),
        }
    } else {
        None
    };

    println!("\nRécapitulatif avant flash :");
    println!("  - Port série    : {port}");
    match &input_hex {
        Some(p) => println!("  - Source .hex   : {}", p.display()),
        None => println!("  - Source .hex   : Dump automatique de la borne (+ backup horodaté)"),
    }
    println!("  - Vérifications : State:A obligatoire + double SHA-256 + relecture avrdude");

    let confirmed = Confirm::with_theme(theme)
        .with_prompt(
            "Confirmez-vous que le véhicule est débranché et souhaitez-vous lancer le flash ?",
        )
        .default(false)
        .interact()?;
    if !confirmed {
        println!("Flash annulé par l'utilisateur.");
        return Ok(());
    }

    run_flash(Some(&port), input_hex.as_deref(), None, manifests)
}

fn wizard_restore(theme: &ColorfulTheme) -> Result<()> {
    let Some(backup_hex) = prompt_hex_file(theme, "Sélectionnez la sauvegarde .hex à restaurer")?
    else {
        return Ok(());
    };
    let Some(port) = prompt_serial_port(theme)? else {
        return Ok(());
    };

    println!("\nRécapitulatif avant restauration :");
    println!("  - Fichier .hex : {}", backup_hex.display());
    println!("  - Port série   : {port}");

    let confirmed = Confirm::with_theme(theme)
        .with_prompt("Confirmez-vous l'écriture de cette sauvegarde sur la borne ?")
        .default(false)
        .interact()?;
    if !confirmed {
        println!("Restauration annulée par l'utilisateur.");
        return Ok(());
    }

    run_restore(&backup_hex, Some(&port), None)
}

fn wizard_patch_only(theme: &ColorfulTheme, manifests: &[PatchManifest]) -> Result<()> {
    let Some(input_hex) =
        prompt_hex_file(theme, "Sélectionnez le fichier .hex officiel en entrée")?
    else {
        return Ok(());
    };

    let default_out = input_hex
        .file_stem()
        .map(|s| format!("{}_patched.hex", s.to_string_lossy()))
        .unwrap_or_else(|| "patched_v00_11_90.hex".to_string());

    let out_str: String = Input::with_theme(theme)
        .with_prompt("Chemin du fichier .hex patché en sortie")
        .default(default_out)
        .interact_text()?;

    run_patch_only(&input_hex, Path::new(out_str.trim()), manifests)
}

fn prompt_serial_port(theme: &ColorfulTheme) -> Result<Option<String>> {
    loop {
        let ports = list_serial_ports();
        let mut items: Vec<String> = ports
            .iter()
            .map(|p| format!("{} — {}", p.name, p.description))
            .collect();
        let refresh_idx = items.len();
        items.push("↻ Rafraîchir la liste des ports".to_string());
        let manual_idx = items.len();
        items.push("✎ Saisir un port manuellement".to_string());
        let cancel_idx = items.len();
        items.push("← Retour au menu principal".to_string());

        let prompt = if ports.is_empty() {
            "Aucun port série détecté — que souhaitez-vous faire ?"
        } else {
            "Sélectionnez le port série de la borne"
        };

        let idx = Select::with_theme(theme)
            .with_prompt(prompt)
            .items(&items)
            .default(0)
            .interact()?;

        if idx < ports.len() {
            return Ok(Some(ports[idx].name.clone()));
        } else if idx == refresh_idx {
            continue;
        } else if idx == manual_idx {
            let port: String = Input::with_theme(theme)
                .with_prompt("Nom du port série (ex: COM3, /dev/ttyUSB0)")
                .interact_text()?;
            let trimmed = port.trim().to_string();
            if !trimmed.is_empty() {
                return Ok(Some(trimmed));
            }
        } else if idx == cancel_idx {
            return Ok(None);
        }
    }
}

fn prompt_hex_file(theme: &ColorfulTheme, prompt: &str) -> Result<Option<PathBuf>> {
    let mut backups = discover_backup_hex_files(Path::new(DEFAULT_BACKUPS_DIR));
    backups.sort();
    backups.reverse();

    let mut items: Vec<String> = backups.iter().map(|p| p.display().to_string()).collect();
    let manual_idx = items.len();
    items.push("✎ Saisir un autre chemin de fichier .hex".to_string());
    items.push("← Retour au menu principal".to_string());

    let idx = Select::with_theme(theme)
        .with_prompt(prompt)
        .items(&items)
        .default(0)
        .interact()?;

    if idx < backups.len() {
        Ok(Some(backups[idx].clone()))
    } else if idx == manual_idx {
        let path_str: String = Input::with_theme(theme)
            .with_prompt("Chemin vers le fichier .hex")
            .interact_text()?;
        let trimmed = path_str.trim();
        if trimmed.is_empty() {
            Ok(None)
        } else {
            Ok(Some(PathBuf::from(trimmed)))
        }
    } else {
        Ok(None)
    }
}

fn discover_backup_hex_files(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    entries
        .filter_map(|e| e.ok().map(|entry| entry.path()))
        .filter(|p| {
            p.is_file()
                && p.extension()
                    .and_then(|ext| ext.to_str())
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("hex"))
        })
        .collect()
}
