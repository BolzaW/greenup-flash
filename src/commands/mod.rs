use std::path::Path;

use anyhow::{Context, Result, bail};
use greenup_driver::discover_candidate_ports;

use crate::auth::{compact_version, normalize_version};
use crate::cli::{Cli, Commands};
use crate::intel_hex::{encode_intel_hex, read_intel_hex_file};
use crate::patch::{PatchManifest, sha256_hex};
use crate::serial_client::{SerialSession, list_serial_ports};

pub async fn run(cli: Cli) -> Result<()> {
    let manifests = PatchManifest::embedded_all()?;

    match cli.command {
        Commands::Info { port } => run_info(port.as_deref(), &manifests),
        Commands::Backup {
            port,
            out,
            avrdude_path,
        } => {
            let _ = (&port, &out, &avrdude_path);
            bail!("La commande `backup` reste à implémenter.")
        }
        Commands::Flash {
            port,
            input_hex,
            avrdude_path,
        } => {
            let _ = (&port, &input_hex, &avrdude_path);
            bail!("La commande `flash` reste à implémenter.")
        }
        Commands::Restore {
            backup_hex,
            port,
            avrdude_path,
        } => {
            let _ = (&backup_hex, &port, &avrdude_path);
            bail!("La commande `restore` reste à implémenter.")
        }
        Commands::PatchOnly {
            input_hex,
            output_hex,
        } => run_patch_only(&input_hex, &output_hex, &manifests),
    }
}

pub fn run_patch_only(
    input_hex: &Path,
    output_hex: &Path,
    manifests: &[PatchManifest],
) -> Result<()> {
    println!("[*] Lecture du firmware source : {}", input_hex.display());
    let source_bytes = read_intel_hex_file(input_hex)?;
    println!(
        "    Taille décodée : {} octets | SHA-256 complet : {}",
        source_bytes.len(),
        sha256_hex(&source_bytes)
    );

    let Some(manifest) = PatchManifest::find_matching_source(manifests, &source_bytes) else {
        let known: Vec<String> = manifests
            .iter()
            .map(|m| {
                format!(
                    "V{} ({} octets, SHA-256 {})",
                    m.source_version, m.source_size, m.source_sha256
                )
            })
            .collect();
        bail!(
            "Aucun patch embarqué ne correspond à ce fichier source.\n\
             Firmwares sources reconnus :\n  - {}",
            known.join("\n  - ")
        );
    };

    println!(
        "[+] Firmware officiel reconnu : V{} -> V{} ({} segments)",
        manifest.source_version, manifest.target_version, manifest.segment_count
    );

    let patched_bytes = manifest
        .apply(&source_bytes)
        .context("Échec de l'application du patch en mémoire")?;

    let ihex_output = encode_intel_hex(&patched_bytes)?;
    if let Some(parent) = output_hex.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent).with_context(|| {
            format!(
                "Impossible de créer le dossier parent : {}",
                parent.display()
            )
        })?;
    }
    std::fs::write(output_hex, ihex_output)
        .with_context(|| format!("Impossible d'écrire le fichier : {}", output_hex.display()))?;

    println!("[+] Patch appliqué et vérifié par double SHA-256 :");
    println!(
        "    - Source : V{} ({} octets) | SHA-256 {}",
        manifest.source_version, manifest.source_size, manifest.source_sha256
    );
    println!(
        "    - Cible  : V{} ({} octets) | SHA-256 {}",
        manifest.target_version, manifest.target_size, manifest.target_sha256
    );
    println!("    - Sortie : {}", output_hex.display());

    Ok(())
}

pub fn run_info(requested_port: Option<&str>, manifests: &[PatchManifest]) -> Result<()> {
    let detected = list_serial_ports();
    let target_port = match requested_port {
        Some(p) if !p.trim().is_empty() => p.trim().to_string(),
        _ => {
            if detected.is_empty() {
                bail!(
                    "Aucun port série détecté sur la machine. \
                     Branchez la borne ou spécifiez --port <PORT>."
                );
            }
            let (candidate, _) = discover_candidate_ports(None, None);
            candidate
        }
    };

    println!("[*] Connexion à la borne sur {target_port} (115200 8N1)...");
    let mut session = SerialSession::open(&target_port)?;
    let info = session.probe_board_info()?;

    fn display_opt(opt: &Option<String>) -> &str {
        opt.as_deref().unwrap_or("<non reçu>")
    }
    let sw_display = info
        .software_version
        .as_deref()
        .map(normalize_version)
        .unwrap_or_else(|| "<non reçu>".to_string());
    let hw_display = info
        .hardware_version
        .as_deref()
        .map(normalize_version)
        .unwrap_or_else(|| "<non reçu>".to_string());

    println!();
    println!("=== Diagnostic borne Legrand Green'up ===");
    println!("  Port               : {}", info.port);
    println!(
        "  Dialogue (ping)    : {}",
        if info.ping_ok {
            "OK (pong)"
        } else {
            "Pas de réponse"
        }
    );
    println!("  Firmware (SW)      : {sw_display}");
    println!("  Matériel (HW)      : {hw_display}");
    println!("  Référence          : {}", display_opt(&info.reference));
    println!(
        "  Numéro de série    : {}",
        display_opt(&info.serial_number)
    );
    println!(
        "  Date de prod.      : {}",
        display_opt(&info.week_year_production)
    );
    println!(
        "  État borne         : {} {}",
        display_opt(&info.state),
        if info.is_idle_state_a() {
            "(au repos — prêt pour flash)"
        } else {
            "(NON au repos — débranchez le véhicule avant tout flash)"
        }
    );
    println!("  Code erreur        : {}", display_opt(&info.error_code));

    println!();
    match info.software_version.as_deref() {
        Some(sw) => {
            let compact = compact_version(sw);
            if let Some(manifest) = PatchManifest::find_by_source_version(manifests, sw) {
                println!(
                    "[+] Patch compatible disponible : V{} -> V{} ({} segments)",
                    manifest.source_version, manifest.target_version, manifest.segment_count
                );
            } else if manifests.iter().any(|m| m.target_version == compact) {
                println!("[+] Cette borne exécute déjà le firmware custom {sw_display} !");
            } else {
                println!("[!] Aucun patch embarqué pour la version détectée ({sw_display}).");
            }
        }
        None => {
            println!(
                "[!] Impossible de déterminer la version firmware (SoftwareVersion? sans réponse)."
            );
        }
    }

    Ok(())
}
