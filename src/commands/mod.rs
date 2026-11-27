use std::io::IsTerminal;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use chrono::Local;
use dialoguer::{Input, Select};
use greenup_driver::discover_candidate_ports;
use indicatif::{ProgressBar, ProgressStyle};

use crate::auth::{compact_version, compute_update_auth, normalize_version};
use crate::avrdude::AvrdudeRunner;
use crate::bootloader_debug;
use crate::cli::{Cli, Commands};
use crate::firmware_trust::{
    FirmwareTrust, precheck_firmware_before_connect, resolve_trust_with_board,
    write_backup_metadata,
};
use crate::i18n::Lang;
use crate::intel_hex::{encode_intel_hex, read_intel_hex_file, strip_bootloader_and_trim_ff};
use crate::patch::{PatchManifest, sha256_hex};
use crate::serial_client::{BoardInfo, SerialSession, list_serial_ports};
use crate::whitelist::find_whitelisted_official;
use crate::wizard;

pub const DEFAULT_BACKUPS_DIR: &str = "backups";

pub async fn run(cli: Cli) -> Result<()> {
    let manifests = PatchManifest::embedded_all()?;
    let lang = cli.lang.unwrap_or_else(Lang::detect_system);

    let Some(command) = cli.command else {
        return wizard::run(&manifests, lang, cli.debug);
    };

    match command {
        Commands::Info { port } => run_info(port.as_deref(), &manifests),
        Commands::Backup {
            port,
            out,
            avrdude_path,
        } => {
            let _ = run_backup(port.as_deref(), out.as_deref(), avrdude_path.as_deref())?;
            Ok(())
        }
        Commands::InstallCustom {
            port,
            input_hex,
            avrdude_path,
        } => run_install_custom(
            port.as_deref(),
            input_hex.as_deref(),
            avrdude_path.as_deref(),
            &manifests,
        ),
        Commands::Flash {
            firmware_hex,
            port,
            avrdude_path,
            allow_unverified,
        } => run_flash(
            &firmware_hex,
            port.as_deref(),
            avrdude_path.as_deref(),
            allow_unverified,
        ),
        Commands::Patch {
            input_hex,
            output_hex,
        } => run_patch(&input_hex, &output_hex, &manifests),
        Commands::Update { .. } => run_update(),
        Commands::DebugBootloader { port } => {
            let target_port = resolve_target_port(port.as_deref())?;
            bootloader_debug::run_debug_menu(&target_port)
        }
    }
}

pub fn run_update() -> Result<()> {
    println!(
        "[!] Option 'update' pas encore développée.\n    \
         Elle permettra prochainement la mise à jour officielle (1.17/1.18 -> 1.19.02) via bdiff embarqué."
    );
    Ok(())
}

pub fn run_patch(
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

    let manifest = find_manifest_or_err(manifests, &source_bytes)?;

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
    let target_port = resolve_target_port(requested_port)?;

    println!("[*] Connexion à la borne sur {target_port} (115200 8N1)...");
    let mut session = SerialSession::open(&target_port)?;
    let info = session.probe_board_info()?;
    drop(session);

    print_board_info(&info, manifests);
    Ok(())
}

pub fn run_backup(
    requested_port: Option<&str>,
    explicit_out: Option<&Path>,
    avrdude_path: Option<&Path>,
) -> Result<PathBuf> {
    let avrdude = AvrdudeRunner::locate_and_verify(avrdude_path)?;
    let target_port = resolve_target_port(requested_port)?;

    println!("[*] Pré-checks sur {target_port}...");
    let info = probe_and_arm_bootloader(&target_port)?;

    let version_tag = info
        .software_version
        .as_deref()
        .map(compact_version)
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| "unknown".to_string());

    let backup_path = match explicit_out {
        Some(path) => path.to_path_buf(),
        None => build_timestamped_backup_path(&version_tag),
    };

    println!(
        "[*] Lecture de la Flash via avrdude -> {} ...",
        backup_path.display()
    );
    avrdude.read_flash(&target_port, &backup_path)?;

    let dumped_raw = read_intel_hex_file(&backup_path)?;
    let trimmed = strip_bootloader_and_trim_ff(&dumped_raw).to_vec();
    let clean_hex = encode_intel_hex(&trimmed)?;
    std::fs::write(&backup_path, clean_hex).with_context(|| {
        format!(
            "Impossible de réécrire la sauvegarde nettoyée : {}",
            backup_path.display()
        )
    })?;

    let meta_path = write_backup_metadata(&backup_path, &info, &trimmed)?;
    let digest = sha256_hex(&trimmed);
    println!("[+] Sauvegarde terminée et nettoyée (zone applicative utile uniquement) !");
    println!("    - Fichier : {}", backup_path.display());
    println!("    - Reçu    : {}", meta_path.display());
    println!(
        "    - Taille  : {} octets (dump brut : {} octets)",
        trimmed.len(),
        dumped_raw.len()
    );
    println!("    - SHA-256 : {digest}");

    if find_whitelisted_official(&trimmed).is_none() {
        println!(
            "\n[i] Version V{version_tag} absente de la whitelist officielle.\n    \
             Le reçu .meta.json généré vous permet de la re-flasher en toute sécurité sur CETTE borne (Niveau 2).\n    \
             Vous pouvez ouvrir une issue GitHub avec la taille ({}) et le SHA-256 ci-dessus pour l'ajouter à la whitelist.",
            trimmed.len()
        );
    }

    Ok(backup_path)
}

pub fn run_install_custom(
    requested_port: Option<&str>,
    input_hex: Option<&Path>,
    avrdude_path: Option<&Path>,
    manifests: &[PatchManifest],
) -> Result<()> {
    // Étape 1 — Pré-checks
    let avrdude = AvrdudeRunner::locate_and_verify(avrdude_path)?;
    let target_port = resolve_target_port(requested_port)?;

    println!("[*] Étape 1/5 — Pré-checks sur {target_port}...");
    let mut session = SerialSession::open(&target_port)?;
    let info = session.probe_board_info()?;
    ensure_idle_state_a(&info)?;

    let current_ver_compact = info
        .software_version
        .as_deref()
        .map(compact_version)
        .unwrap_or_default();
    let already_patched = manifests
        .iter()
        .any(|m| m.target_version == current_ver_compact);

    if already_patched && input_hex.is_none() {
        drop(session);
        bail!(
            "Cette borne exécute déjà le firmware custom V{current_ver_compact}.\n\
             Pour la mettre à jour, fournissez votre sauvegarde officielle d'origine via :\n\
             greenup-flash install-custom --port {target_port} --input-hex ./{DEFAULT_BACKUPS_DIR}/backup_011902_....hex"
        );
    }

    if input_hex.is_none()
        && !already_patched
        && PatchManifest::find_by_source_version(manifests, &current_ver_compact).is_none()
    {
        let sw_display = info
            .software_version
            .as_deref()
            .map(normalize_version)
            .unwrap_or_else(|| "<inconnu>".to_string());
        println!(
            "\n[!] Version firmware inattendue détectée ({sw_display}) : aucun patch embarqué ne s'applique à cette version."
        );
        if std::io::stdin().is_terminal() {
            println!(
                "\n{}",
                dialoguer::console::style(
                    "Le patch ne pourra pas être appliqué. Voulez-vous tout de même effectuer la sauvegarde (dump) de cette version ?"
                )
                .bold()
            );
            println!();
            let idx = Select::new()
                .items(&["Non", "Oui"])
                .default(0)
                .interact()?;
            let dump_anyway = idx == 1;
            if !dump_anyway {
                drop(session);
                bail!(
                    "Opération interrompue par l'utilisateur (version {sw_display} non patchable)."
                );
            }
        } else {
            drop(session);
            bail!(
                "Version {sw_display} non supportée pour le patch (utilisez `backup` pour sauvegarder uniquement)."
            );
        }
    }

    let identity = info.to_auth_identity()?;
    let auth_code = compute_update_auth(&identity)?;

    // Étape 2 & 3 — Dump Flash (si --input-hex non fourni) + Patch en mémoire
    if let Some(hex_path) = input_hex {
        println!(
            "[*] Étape 2/5 — Chargement du firmware source fourni : {}",
            hex_path.display()
        );
        let source_bytes = read_intel_hex_file(hex_path)?;
        return finish_patch_and_write(
            &avrdude,
            &target_port,
            &source_bytes,
            None,
            false,
            Some(session),
            &auth_code,
            manifests,
        );
    }

    println!("[*] Étape 2/5 — Armement du bootloader pour sauvegarde préalable...");
    session.arm_bootloader(&auth_code)?;
    drop(session);
    wait_for_bootloader_boot(Duration::from_secs(9));

    let backup_path = build_timestamped_backup_path(if current_ver_compact.is_empty() {
        "unknown"
    } else {
        &current_ver_compact
    });
    println!(
        "[*] Étape 3/5 — Lecture Flash vers {} ...",
        backup_path.display()
    );
    avrdude.read_flash(&target_port, &backup_path)?;
    let raw_bytes = read_intel_hex_file(&backup_path)?;
    let bytes = strip_bootloader_and_trim_ff(&raw_bytes).to_vec();
    let clean_hex = encode_intel_hex(&bytes)?;
    std::fs::write(&backup_path, clean_hex).with_context(|| {
        format!(
            "Impossible de réécrire la sauvegarde nettoyée : {}",
            backup_path.display()
        )
    })?;
    let meta_path = write_backup_metadata(&backup_path, &info, &bytes)?;
    println!(
        "[+] Sauvegarde conservée : {} ({} octets utiles, reçu {})",
        backup_path.display(),
        bytes.len(),
        meta_path.display()
    );

    // Réouverture différée après redémarrage pour la phase d'écriture
    finish_patch_and_write(
        &avrdude,
        &target_port,
        &bytes,
        Some(&backup_path),
        true,
        None,
        &auth_code,
        manifests,
    )
}

#[allow(clippy::too_many_arguments)]
fn finish_patch_and_write(
    avrdude: &AvrdudeRunner,
    target_port: &str,
    source_bytes: &[u8],
    backup_path: Option<&Path>,
    needs_reboot_wait_before_write: bool,
    active_session: Option<SerialSession>,
    auth_code: &str,
    manifests: &[PatchManifest],
) -> Result<()> {
    // Vérification SHA-256 source + application du patch en mémoire + vérification SHA-256 cible
    let manifest = find_manifest_or_err(manifests, source_bytes)?;
    println!(
        "[+] Empreinte SHA-256 source validée (V{} -> V{}). Application du patch en mémoire...",
        manifest.source_version, manifest.target_version
    );
    let patched_bytes = manifest
        .apply(source_bytes)
        .context("Échec de vérification d'intégrité lors du patch en mémoire")?;
    println!(
        "[+] Empreinte SHA-256 cible validée ({}).",
        manifest.target_sha256
    );

    let temp_hex_path = std::env::temp_dir().join(format!(
        "greenup_flash_patched_{}_{}.hex",
        manifest.target_version,
        Local::now().format("%Y%m%d_%H%M%S")
    ));
    let ihex_content = encode_intel_hex(&patched_bytes)?;
    std::fs::write(&temp_hex_path, ihex_content).with_context(|| {
        format!(
            "Impossible d'écrire le fichier temporaire : {}",
            temp_hex_path.display()
        )
    })?;

    // Étape 4 — Armement bootloader + Flash & vérification avrdude
    let write_result = (|| -> Result<()> {
        if needs_reboot_wait_before_write {
            println!("[*] Étape 4/5 — Attente du redémarrage de la borne avant écriture...");
            let mut session = wait_for_board_ready(target_port, Duration::from_secs(12))?;
            session.arm_bootloader(auth_code)?;
            drop(session);
        } else if let Some(mut session) = active_session {
            println!("[*] Étape 4/5 — Armement du bootloader avant écriture...");
            session.arm_bootloader(auth_code)?;
            drop(session);
        }
        wait_for_bootloader_boot(Duration::from_secs(9));

        println!("[*] Écriture et vérification Flash via avrdude...");
        avrdude.write_flash(target_port, &temp_hex_path)?;
        Ok(())
    })();

    let _ = std::fs::remove_file(&temp_hex_path);
    write_result?;

    // Étape 5 — Validation post-flash
    println!("[*] Étape 5/5 — Attente du redémarrage du firmware patché...");
    let mut post_session = wait_for_board_ready(target_port, Duration::from_secs(12))?;
    let post_info = post_session.probe_board_info()?;
    drop(post_session);

    let active_ver = post_info
        .software_version
        .as_deref()
        .map(normalize_version)
        .unwrap_or_else(|| "<non reçu>".to_string());

    println!();
    println!("====================================================");
    println!("  FLASH TERMINÉ ET VÉRIFIÉ AVEC SUCCÈS !");
    println!("====================================================");
    println!("  Version active : {active_ver}");
    println!(
        "  État borne     : {}",
        post_info.state.as_deref().unwrap_or("<non reçu>")
    );
    if let Some(bp) = backup_path {
        println!("  Backup conservé: {}", bp.display());
    }
    println!("====================================================");

    Ok(())
}

pub fn run_flash(
    firmware_hex: &Path,
    requested_port: Option<&str>,
    avrdude_path: Option<&Path>,
    allow_unverified: bool,
) -> Result<()> {
    let avrdude = AvrdudeRunner::locate_and_verify(avrdude_path)?;

    println!(
        "[*] Validation du fichier firmware : {}",
        firmware_hex.display()
    );
    let raw = read_intel_hex_file(firmware_hex)?;
    let actual_sha = sha256_hex(&raw);
    println!("    Taille : {} octets | SHA-256 : {actual_sha}", raw.len());

    let prechecked_meta = precheck_firmware_before_connect(firmware_hex, &raw, allow_unverified)?;

    let target_port = resolve_target_port(requested_port)?;
    println!("[*] Connexion et pré-checks sur {target_port}...");
    let mut session = SerialSession::open(&target_port)?;
    let info = session.probe_board_info()?;
    ensure_idle_state_a(&info)?;

    let trust = resolve_trust_with_board(&raw, prechecked_meta, &info, allow_unverified)?;
    match &trust {
        FirmwareTrust::Level1Whitelisted(official) => {
            println!(
                "[+] Niveau 1 (Whitelist) : Firmware autorisé reconnu ({}, {} octets)",
                official.version, official.size
            );
        }
        FirmwareTrust::Level2VerifiedBackup(meta) => {
            println!(
                "[+] Niveau 2 (Backup authentifié) : Version hors whitelist, reconnue comme sauvegarde intacte de CETTE borne."
            );
            println!(
                "    - SN borne : {} | Version : {} | Créé le : {}",
                meta.serial_number,
                meta.software_version.as_deref().unwrap_or("<inconnu>"),
                meta.created_at
            );
            println!("    - Contrôles AVR ATmega2560 & empreinte Legrand : OK");
        }
        FirmwareTrust::Level3UnverifiedExpert { size, sha256 } => {
            println!(
                "\n[!] NIVEAU 3 (MODE EXPERT --allow-unverified) :\n    \
                 Ce binaire ({size} octets, SHA-256 {sha256}) ne figure NI dans la whitelist,\n    \
                 NI comme sauvegarde authentifiée de cette borne.\n    \
                 Les contrôles structurels AVR ATmega2560 et marqueurs vitaux Legrand ont réussi."
            );
            if !std::io::stdin().is_terminal() {
                drop(session);
                bail!(
                    "Mode Niveau 3 (--allow-unverified) : confirmation interactive requise (tapez FLASH)."
                );
            }
            let confirmation: String = Input::new()
                .with_prompt("Tapez FLASH en majuscules pour confirmer l'écriture")
                .interact_text()?;
            if confirmation.trim() != "FLASH" {
                drop(session);
                bail!("Flash Niveau 3 annulé (confirmation 'FLASH' non saisie).");
            }
        }
    }

    let identity = info.to_auth_identity()?;
    let auth_code = compute_update_auth(&identity)?;
    println!("[*] Envoi de UpdateAuth:... pour armer le bootloader...");
    session.arm_bootloader(&auth_code)?;
    println!("[+] Bootloader armé (UpdateCodeOK). Libération du port série...");
    drop(session);
    wait_for_bootloader_boot(Duration::from_secs(9));

    println!("[*] Écriture et vérification Flash via avrdude...");
    avrdude.write_flash(&target_port, firmware_hex)?;

    println!("[*] Attente du redémarrage de la borne...");
    let mut post_session = wait_for_board_ready(&target_port, Duration::from_secs(12))?;
    let post_info = post_session.probe_board_info()?;
    drop(post_session);

    let active_ver = post_info
        .software_version
        .as_deref()
        .map(normalize_version)
        .unwrap_or_else(|| "<non reçu>".to_string());
    println!("[+] Flash réussi ! Version active : {active_ver}");

    Ok(())
}

fn probe_and_arm_bootloader(target_port: &str) -> Result<BoardInfo> {
    let mut session = SerialSession::open(target_port)?;
    let info = session.probe_board_info()?;
    ensure_idle_state_a(&info)?;

    let identity = info.to_auth_identity()?;
    let auth_code = compute_update_auth(&identity)?;
    println!("[*] Envoi de UpdateAuth:... pour armer le bootloader...");
    session.arm_bootloader(&auth_code)?;
    println!("[+] Bootloader armé (UpdateCodeOK). Libération du port série...");
    drop(session);
    wait_for_bootloader_boot(Duration::from_secs(9));

    Ok(info)
}

fn wait_for_bootloader_boot(total: Duration) {
    let steps = (total.as_millis() / 100) as u64;
    let pb = ProgressBar::new(steps);
    pb.set_style(
        ProgressStyle::with_template(
            "  Chargement du bootloader [{bar:30.cyan/blue}] {elapsed_precise}",
        )
        .unwrap_or_else(|_| ProgressStyle::default_bar())
        .progress_chars("##-"),
    );
    for _ in 0..steps {
        std::thread::sleep(Duration::from_millis(100));
        pb.inc(1);
    }
    pb.finish_and_clear();
}

fn wait_for_board_ready(port: &str, timeout: Duration) -> Result<SerialSession> {
    std::thread::sleep(Duration::from_secs(3));
    let deadline = Instant::now() + timeout;

    while Instant::now() < deadline {
        if let Ok(mut session) = SerialSession::open(port) {
            let _ = session.send_supervisor_handshake();
            if let Ok(Some(true)) = session.query_until(
                &greenup_protocol::Command::Ping,
                Duration::from_millis(800),
                |_, ev| matches!(ev, greenup_protocol::ProtocolEvent::Pong).then_some(true),
            ) {
                return Ok(session);
            }
        }
        std::thread::sleep(Duration::from_millis(400));
    }

    bail!(
        "La borne sur '{port}' n'a pas répondu après redémarrage dans le délai imparti ({} s).",
        timeout.as_secs()
    )
}

fn ensure_idle_state_a(info: &BoardInfo) -> Result<()> {
    if !info.is_idle_state_a() {
        let state = info.state.as_deref().unwrap_or("<inconnu>");
        bail!(
            "Opération refusée par sécurité : la borne n'est pas au repos (State:{state} au lieu de State:A).\n\
             Débranchez impérativement tout véhicule puis réessayez."
        );
    }
    Ok(())
}

fn resolve_target_port(requested_port: Option<&str>) -> Result<String> {
    match requested_port {
        Some(p) if !p.trim().is_empty() => Ok(p.trim().to_string()),
        _ => {
            let detected = list_serial_ports();
            if detected.is_empty() {
                bail!(
                    "Aucun port série détecté sur la machine. \
                     Branchez la borne ou spécifiez --port <PORT>."
                );
            }
            let (candidate, _) = discover_candidate_ports(None, None);
            Ok(candidate)
        }
    }
}

fn build_timestamped_backup_path(version_tag: &str) -> PathBuf {
    let ts = Local::now().format("%Y%m%d_%H%M%S");
    PathBuf::from(DEFAULT_BACKUPS_DIR).join(format!("backup_{version_tag}_{ts}.hex"))
}

fn find_manifest_or_err<'a>(
    manifests: &'a [PatchManifest],
    source_bytes: &[u8],
) -> Result<&'a PatchManifest> {
    if let Some(manifest) = PatchManifest::find_matching_source(manifests, source_bytes) {
        return Ok(manifest);
    }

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
        "Aucun patch embarqué ne correspond à cette image source (arrêt immédiat sans écriture).\n\
         Firmwares sources reconnus :\n  - {}",
        known.join("\n  - ")
    );
}

fn print_board_info(info: &BoardInfo, manifests: &[PatchManifest]) {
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
}
