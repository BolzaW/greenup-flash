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
use crate::bsdiff_update::{OFFICIAL_UPDATE_PATCHES, OfficialUpdatePatch};
use crate::cli::{Cli, Commands};
use crate::firmware_trust::{
    FirmwareTrust, precheck_firmware_before_connect, resolve_trust_with_board,
    write_backup_metadata,
};
use crate::i18n::{Lang, Messages};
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
        Commands::InstallCustom { port, avrdude_path } => {
            run_install_custom(port.as_deref(), avrdude_path.as_deref(), &manifests, lang)
        }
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
        Commands::Update {
            input_hex,
            output_hex,
        } => run_update(&input_hex, &output_hex),
        Commands::DebugBootloader { port } => {
            let target_port = resolve_target_port(port.as_deref())?;
            bootloader_debug::run_debug_menu(&target_port)
        }
    }
}

pub fn run_update(input_hex: &Path, output_hex: &Path) -> Result<()> {
    println!(
        "[*] Lecture du firmware officiel source : {}",
        input_hex.display()
    );
    let source_bytes = read_intel_hex_file(input_hex)?;
    println!(
        "    Taille décodée : {} octets | SHA-256 complet : {}",
        source_bytes.len(),
        sha256_hex(&source_bytes)
    );

    let Some(updater) = OfficialUpdatePatch::find_matching_source(&source_bytes) else {
        let supported: Vec<String> = OFFICIAL_UPDATE_PATCHES
            .iter()
            .map(|u| {
                format!(
                    "V{} ({} octets, SHA-256 {}) -> V{}",
                    u.source_version, u.source_size, u.source_sha256, u.target_version
                )
            })
            .collect();
        bail!(
            "Aucune mise à jour officielle bsdiff embarquée ne correspond à ce fichier source.\n\
             Versions sources supportées pour `update` :\n  - {}",
            supported.join("\n  - ")
        );
    };

    println!(
        "[*] Application de la mise à jour officielle bsdiff : V{} -> V{} ...",
        updater.source_version, updater.target_version
    );
    let updated_bytes = updater.apply(&source_bytes)?;

    let ihex_output = encode_intel_hex(&updated_bytes)?;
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

    println!("[+] Mise à jour officielle reconstituée et vérifiée par double SHA-256 :");
    println!(
        "    - Source : V{} ({} octets) | SHA-256 {}",
        updater.source_version, updater.source_size, updater.source_sha256
    );
    println!(
        "    - Cible  : V{} ({} octets) | SHA-256 {}",
        updater.target_version, updater.target_size, updater.target_sha256
    );
    println!("    - Sortie : {}", output_hex.display());
    println!(
        "    - Note   : ce fichier V{} officiel est reconnu dans la whitelist (prêt pour `flash` ou `patch`).",
        updater.target_version
    );

    Ok(())
}

pub fn run_patch(input_hex: &Path, output_hex: &Path, manifests: &[PatchManifest]) -> Result<()> {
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
    let (session, info) = open_and_probe_with_spinner(&target_port)?;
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
    avrdude_path: Option<&Path>,
    manifests: &[PatchManifest],
    lang: Lang,
) -> Result<()> {
    // Étape 1/6 — Info & pré-checks
    let avrdude = AvrdudeRunner::locate_and_verify(avrdude_path)?;
    let target_port = resolve_target_port(requested_port)?;

    println!("[*] Étape 1/6 — Info & pré-checks sur {target_port}...");
    let (session, info) = open_and_probe_with_spinner(&target_port)?;
    ensure_idle_state_a(&info)?;

    let current_ver_compact = info
        .software_version
        .as_deref()
        .map(compact_version)
        .unwrap_or_default();
    let already_patched = manifests
        .iter()
        .any(|m| m.target_version == current_ver_compact);

    if already_patched {
        drop(session);
        bail!(
            "Cette borne exécute déjà le firmware custom V{current_ver_compact}.\n\
             Pour intervenir manuellement (restaurer, mettre à jour ou patcher un fichier local), utilisez les commandes unitaires : `backup`, `update`, `patch`, `flash`."
        );
    }

    let direct_patch = PatchManifest::find_by_source_version(manifests, &current_ver_compact);
    let via_update = OfficialUpdatePatch::find_by_source_version(&current_ver_compact)
        .filter(|u| PatchManifest::find_by_source_version(manifests, u.target_version).is_some());

    if let Some(u) = via_update {
        println!(
            "[i] Version officielle V{} détectée : une mise à jour automatique vers V{} (bsdiff) sera appliquée avant le patch custom.",
            u.source_version, u.target_version
        );
    } else if direct_patch.is_none() {
        let sw_display = info
            .software_version
            .as_deref()
            .map(normalize_version)
            .unwrap_or_else(|| "<inconnu>".to_string());
        println!(
            "\n[!] Version firmware non supportée ({sw_display}) : ni patch custom direct, ni mise à jour officielle bsdiff embarquée pour cette version."
        );
        if std::io::stdin().is_terminal() {
            println!(
                "\n{}",
                dialoguer::console::style(
                    "L'installation custom ne pourra pas aller au bout. Voulez-vous tout de même effectuer la sauvegarde (dump) de cette version ?"
                )
                .bold()
            );
            println!();
            let idx = Select::new().items(&["Non", "Oui"]).default(0).interact()?;
            let dump_anyway = idx == 1;
            if !dump_anyway {
                drop(session);
                bail!(
                    "Opération interrompue par l'utilisateur (version {sw_display} non supportée)."
                );
            }
        } else {
            drop(session);
            bail!(
                "Version {sw_display} non supportée pour `install-custom` (utilisez `backup` pour sauvegarder uniquement)."
            );
        }
    }

    let identity = info.to_auth_identity()?;
    let auth_code = compute_update_auth(&identity)?;

    // Étape 2/6 — Bootloader & lecture Flash (sauvegarde + reçu .meta.json)
    println!("[*] Étape 2/6 — Armement du bootloader pour sauvegarde préalable...");
    arm_and_prepare_bootloader(session, &auth_code)?;

    let backup_path = build_timestamped_backup_path(if current_ver_compact.is_empty() {
        "unknown"
    } else {
        &current_ver_compact
    });
    println!("[*] Lecture Flash vers {} ...", backup_path.display());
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

    // Étape 3/6 — Mise à jour intermédiaire bsdiff vers V01.19.02 si nécessaire
    let base_bytes = if let Some(updater) = OfficialUpdatePatch::find_matching_source(&bytes) {
        println!(
            "[*] Étape 3/6 — Mise à jour officielle en mémoire (bsdiff V{} -> V{})...",
            updater.source_version, updater.target_version
        );
        let updated = updater.apply(&bytes)?;
        println!(
            "[+] Firmware V{} reconstitué et validé par double SHA-256 ({} octets).",
            updater.target_version,
            updated.len()
        );
        updated
    } else {
        println!("[*] Étape 3/6 — Aucune mise à jour officielle préalable nécessaire.");
        bytes
    };

    // Étape 4/6 — Application du patch custom en mémoire + double vérification SHA-256
    println!("[*] Étape 4/6 — Application du patch custom en mémoire...");
    let manifest = find_manifest_or_err(manifests, &base_bytes)?;
    println!(
        "[+] Empreinte SHA-256 source validée (V{} -> V{}). Application du patch...",
        manifest.source_version, manifest.target_version
    );
    let patched_bytes = manifest
        .apply(&base_bytes)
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

    // Confirmation ultime juste avant la phase d'écriture Flash (les étapes 1 à 4 sont 100 % en lecture/mémoire)
    if std::io::stdin().is_terminal() {
        let msg = Messages::load(lang);
        println!();
        println!(
            "{}",
            dialoguer::console::style(&msg.install_custom_confirm)
                .yellow()
                .bold()
        );
        println!();
        let items = [msg.no_label.as_str(), msg.yes_label.as_str()];
        let idx = Select::new().items(&items).default(0).interact()?;
        if idx != 1 {
            let _ = std::fs::remove_file(&temp_hex_path);
            println!("{}", msg.install_custom_cancelled);
            println!(
                "    (Votre sauvegarde reste disponible : {})",
                backup_path.display()
            );
            return Ok(());
        }
        println!();
    }

    // Étape 5/6 — Info post-reboot, armement bootloader & écriture Flash via avrdude
    let write_result = (|| -> Result<()> {
        println!("[*] Étape 5/6 — Attente du redémarrage, contrôle info et armement bootloader...");
        let (session, pre_write_info) =
            wait_and_probe_with_spinner(&target_port, Duration::from_secs(12))?;
        ensure_idle_state_a(&pre_write_info)?;
        let write_auth = compute_update_auth(&pre_write_info.to_auth_identity()?)?;
        arm_and_prepare_bootloader(session, &write_auth)?;

        println!("[*] Écriture et vérification Flash via avrdude...");
        avrdude.write_flash(&target_port, &temp_hex_path)?;
        Ok(())
    })();

    let _ = std::fs::remove_file(&temp_hex_path);
    write_result?;

    // Étape 6/6 — Validation post-flash
    println!("[*] Étape 6/6 — Attente du redémarrage du firmware patché...");
    let (post_session, post_info) =
        wait_and_probe_with_spinner(&target_port, Duration::from_secs(12))?;
    drop(post_session);

    let active_ver = post_info
        .software_version
        .as_deref()
        .map(normalize_version)
        .unwrap_or_else(|| "<non reçu>".to_string());

    println!();
    println!("====================================================");
    println!("  INSTALLATION CUSTOM TERMINÉE ET VÉRIFIÉE !");
    println!("====================================================");
    println!("  Version active : {active_ver}");
    println!(
        "  État borne     : {}",
        post_info.state.as_deref().unwrap_or("<non reçu>")
    );
    println!("  Backup conservé: {}", backup_path.display());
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
    let (session, info) = open_and_probe_with_spinner(&target_port)?;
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
    arm_and_prepare_bootloader(session, &auth_code)?;

    println!("[*] Écriture et vérification Flash via avrdude...");
    avrdude.write_flash(&target_port, firmware_hex)?;

    println!("[*] Attente du redémarrage de la borne...");
    let (post_session, post_info) =
        wait_and_probe_with_spinner(&target_port, Duration::from_secs(12))?;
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
    let (session, info) = open_and_probe_with_spinner(target_port)?;
    ensure_idle_state_a(&info)?;

    let identity = info.to_auth_identity()?;
    let auth_code = compute_update_auth(&identity)?;
    println!("[*] Envoi de UpdateAuth:... pour armer le bootloader...");
    arm_and_prepare_bootloader(session, &auth_code)?;

    Ok(info)
}

fn with_spinner<T, F>(label: &str, f: F) -> Result<T>
where
    F: FnOnce() -> Result<T>,
{
    let pb = ProgressBar::new_spinner();
    pb.set_style(
        ProgressStyle::with_template("  {spinner:.cyan} {msg}")
            .unwrap_or_else(|_| ProgressStyle::default_spinner()),
    );
    pb.set_message(label.to_string());
    pb.enable_steady_tick(Duration::from_millis(80));
    let res = f();
    pb.finish_and_clear();
    res
}

fn open_and_probe_with_spinner(target_port: &str) -> Result<(SerialSession, BoardInfo)> {
    with_spinner("Lecture des informations de la borne...", || {
        let mut session = SerialSession::open(target_port)?;
        let info = session.probe_board_info()?;
        Ok((session, info))
    })
}

fn wait_and_probe_with_spinner(
    target_port: &str,
    timeout: Duration,
) -> Result<(SerialSession, BoardInfo)> {
    with_spinner(
        "Attente du redémarrage et lecture des informations...",
        || {
            let mut session = wait_for_board_ready(target_port, timeout)?;
            let info = session.probe_board_info()?;
            Ok((session, info))
        },
    )
}

/// Arme le bootloader (`UpdateCodeOK` + `0x1B`), attend 10 s (marge WDT ATmega2560 à 5 V),
/// envoie `0x00` + 50 ms pour synchroniser le bootloader STK500v2, puis libère le port série.
fn arm_and_prepare_bootloader(mut session: SerialSession, auth_code: &str) -> Result<()> {
    with_spinner("Envoi de UpdateAuth et attente de confirmation...", || {
        session.arm_bootloader(auth_code)
    })?;
    println!("[+] Bootloader armé (UpdateCodeOK). Attente du basculement...");
    wait_for_bootloader_boot(Duration::from_secs(10));
    session.send_bytes(&[0x00])?;
    std::thread::sleep(Duration::from_millis(50));
    drop(session);
    Ok(())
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
            } else if let Some(updater) = OfficialUpdatePatch::find_by_source_version(sw) {
                if let Some(manifest) =
                    PatchManifest::find_by_source_version(manifests, updater.target_version)
                {
                    println!(
                        "[+] Compatible avec install-custom : mise à jour auto V{} -> V{} (bsdiff) puis patch custom V{} -> V{} ({} segments)",
                        updater.source_version,
                        updater.target_version,
                        manifest.source_version,
                        manifest.target_version,
                        manifest.segment_count
                    );
                } else {
                    println!(
                        "[+] Mise à jour officielle disponible : V{} -> V{} (bsdiff)",
                        updater.source_version, updater.target_version
                    );
                }
            } else if manifests.iter().any(|m| m.target_version == compact) {
                println!("[+] Cette borne exécute déjà le firmware custom {sw_display} !");
            } else {
                println!(
                    "[!] Aucun patch ni mise à jour embarqué pour la version détectée ({sw_display})."
                );
            }
        }
        None => {
            println!(
                "[!] Impossible de déterminer la version firmware (SoftwareVersion? sans réponse)."
            );
        }
    }
}
