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
use crate::eeprom;
use crate::firmware_trust::{
    FirmwareTrust, precheck_firmware_before_connect, resolve_trust_offline,
    resolve_trust_with_board, write_backup_metadata_with_eeprom,
};
use crate::i18n::{self, Lang, Messages};
use crate::intel_hex::{encode_intel_hex, read_intel_hex_file, strip_bootloader_and_trim_ff};
use crate::patch::{PatchManifest, sha256_hex};
use crate::self_update;
use crate::serial_client::{BoardInfo, SerialSession, list_serial_ports};
use crate::whitelist::find_whitelisted_official;
use crate::wizard;

pub const DEFAULT_BACKUPS_DIR: &str = "backups";

/// Timings for the bootloader arming cycle and post-flash reconnection.
///
/// Default values match real ATmega2560 hardware (8 s watchdog + 5 V margin).
#[derive(Debug, Clone, Copy)]
pub struct TimingConfig {
    pub bootloader_boot_wait: Duration,
    pub wake_settle: Duration,
    pub post_flash_initial_wait: Duration,
    pub post_flash_probe_timeout: Duration,
    pub handshake_settle: Duration,
    pub poll_retry_delay: Duration,
    pub interactive_confirm: bool,
}

impl Default for TimingConfig {
    fn default() -> Self {
        Self {
            bootloader_boot_wait: Duration::from_secs(10),
            wake_settle: Duration::from_millis(50),
            post_flash_initial_wait: Duration::from_secs(3),
            post_flash_probe_timeout: Duration::from_secs(12),
            handshake_settle: Duration::from_millis(200),
            poll_retry_delay: Duration::from_millis(400),
            interactive_confirm: true,
        }
    }
}

impl TimingConfig {
    /// Deterministic accelerated profile for automated test suites.
    pub fn fast_for_tests() -> Self {
        Self {
            bootloader_boot_wait: Duration::from_millis(120),
            wake_settle: Duration::from_millis(20),
            post_flash_initial_wait: Duration::from_millis(40),
            post_flash_probe_timeout: Duration::from_secs(4),
            handshake_settle: Duration::from_millis(25),
            poll_retry_delay: Duration::from_millis(40),
            interactive_confirm: false,
        }
    }
}

pub async fn run(cli: Cli) -> Result<()> {
    self_update::cleanup_old_binary();
    let manifests = PatchManifest::embedded_all()?;
    let lang = cli.lang.unwrap_or_else(Lang::detect_system);
    i18n::set_lang(lang);

    let Some(command) = cli.command else {
        return wizard::run(&manifests, lang, cli.debug);
    };

    match command {
        Commands::Info { port } => run_info(port.as_deref(), &manifests),
        Commands::Backup {
            port,
            out,
            avrdude_path,
            no_eeprom,
        } => {
            let _ = run_backup_with_options(
                port.as_deref(),
                out.as_deref(),
                avrdude_path.as_deref(),
                !no_eeprom,
            )?;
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
        Commands::Rescue {
            firmware_hex,
            port,
            timeout,
            avrdude_path,
            allow_unverified,
        } => run_rescue(
            &firmware_hex,
            port.as_deref(),
            Duration::from_secs(timeout.max(5)),
            avrdude_path.as_deref(),
            allow_unverified,
        ),
        Commands::RestoreEeprom {
            eeprom_file,
            port,
            rescue,
            timeout,
            allow_mismatch,
        } => run_restore_eeprom(
            &eeprom_file,
            port.as_deref(),
            rescue,
            Duration::from_secs(timeout.max(5)),
            allow_mismatch,
        ),
        Commands::Patch {
            input_hex,
            output_hex,
        } => run_patch(&input_hex, &output_hex, &manifests),
        Commands::Update {
            input_hex,
            output_hex,
        } => run_update(&input_hex, &output_hex),
        Commands::SelfUpdate { check, force } => self_update::run_self_update(check, force),
        Commands::DebugBootloader { port } => {
            let target_port = resolve_target_port(port.as_deref())?;
            bootloader_debug::run_debug_menu(&target_port)
        }
    }
}

pub fn run_update(input_hex: &Path, output_hex: &Path) -> Result<()> {
    let m = i18n::msg();
    println!(
        "{}",
        m.cmd_update_reading
            .replace("{path}", &input_hex.display().to_string())
    );
    let source_bytes = read_intel_hex_file(input_hex)?;
    let source_sha = sha256_hex(&source_bytes);
    println!(
        "{}",
        m.cmd_update_decoded
            .replace("{size}", &source_bytes.len().to_string())
            .replace("{sha}", &source_sha)
    );

    let Some(updater) = OfficialUpdatePatch::find_matching_source(&source_bytes) else {
        let supported: Vec<String> = OFFICIAL_UPDATE_PATCHES
            .iter()
            .map(|u| {
                m.cmd_update_supported_item
                    .replace("{src}", u.source_version)
                    .replace("{size}", &u.source_size.to_string())
                    .replace("{sha}", u.source_sha256)
                    .replace("{tgt}", u.target_version)
            })
            .collect();
        bail!(
            "{}",
            m.cmd_update_no_match
                .replace("{supported}", &supported.join("\n  - "))
        );
    };

    println!(
        "{}",
        m.cmd_update_applying
            .replace("{src}", updater.source_version)
            .replace("{tgt}", updater.target_version)
    );
    let updated_bytes = updater.apply(&source_bytes)?;

    let ihex_output = encode_intel_hex(&updated_bytes)?;
    if let Some(parent) = output_hex.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent).with_context(|| {
            m.err_parent_dir
                .replace("{path}", &parent.display().to_string())
        })?;
    }
    std::fs::write(output_hex, ihex_output).with_context(|| {
        m.err_write_file
            .replace("{path}", &output_hex.display().to_string())
    })?;

    println!("{}", m.cmd_update_done);
    println!(
        "{}",
        m.cmd_update_source_line
            .replace("{ver}", updater.source_version)
            .replace("{size}", &updater.source_size.to_string())
            .replace("{sha}", updater.source_sha256)
    );
    println!(
        "{}",
        m.cmd_update_target_line
            .replace("{ver}", updater.target_version)
            .replace("{size}", &updater.target_size.to_string())
            .replace("{sha}", updater.target_sha256)
    );
    println!(
        "{}",
        m.cmd_update_output_line
            .replace("{path}", &output_hex.display().to_string())
    );
    println!(
        "{}",
        m.cmd_update_note_line
            .replace("{ver}", updater.target_version)
    );

    Ok(())
}

pub fn run_patch(input_hex: &Path, output_hex: &Path, manifests: &[PatchManifest]) -> Result<()> {
    let m = i18n::msg();
    println!(
        "{}",
        m.cmd_patch_reading
            .replace("{path}", &input_hex.display().to_string())
    );
    let source_bytes = read_intel_hex_file(input_hex)?;
    let source_sha = sha256_hex(&source_bytes);
    println!(
        "{}",
        m.cmd_patch_decoded
            .replace("{size}", &source_bytes.len().to_string())
            .replace("{sha}", &source_sha)
    );

    let manifest = find_manifest_or_err(manifests, &source_bytes)?;

    println!(
        "{}",
        m.cmd_patch_recognized
            .replace("{src}", &manifest.source_version)
            .replace("{tgt}", &manifest.target_version)
            .replace("{count}", &manifest.segment_count.to_string())
    );

    let patched_bytes = manifest
        .apply(&source_bytes)
        .context(m.cmd_patch_apply_err.clone())?;

    let ihex_output = encode_intel_hex(&patched_bytes)?;
    if let Some(parent) = output_hex.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent).with_context(|| {
            m.err_parent_dir
                .replace("{path}", &parent.display().to_string())
        })?;
    }
    std::fs::write(output_hex, ihex_output).with_context(|| {
        m.err_write_file
            .replace("{path}", &output_hex.display().to_string())
    })?;

    println!("{}", m.cmd_patch_done);
    println!(
        "{}",
        m.cmd_patch_source_line
            .replace("{ver}", &manifest.source_version)
            .replace("{size}", &manifest.source_size.to_string())
            .replace("{sha}", &manifest.source_sha256)
    );
    println!(
        "{}",
        m.cmd_patch_target_line
            .replace("{ver}", &manifest.target_version)
            .replace("{size}", &manifest.target_size.to_string())
            .replace("{sha}", &manifest.target_sha256)
    );
    println!(
        "{}",
        m.cmd_patch_output_line
            .replace("{path}", &output_hex.display().to_string())
    );

    Ok(())
}

pub fn run_info(requested_port: Option<&str>, manifests: &[PatchManifest]) -> Result<()> {
    let m = i18n::msg();
    let target_port = resolve_target_port(requested_port)?;

    println!("{}", m.cmd_info_connecting.replace("{port}", &target_port));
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
    run_backup_with_options(requested_port, explicit_out, avrdude_path, true)
}

pub fn run_backup_with_options(
    requested_port: Option<&str>,
    explicit_out: Option<&Path>,
    avrdude_path: Option<&Path>,
    include_eeprom: bool,
) -> Result<PathBuf> {
    run_backup_with_timing_and_options(
        requested_port,
        explicit_out,
        avrdude_path,
        TimingConfig::default(),
        include_eeprom,
    )
}

pub fn run_backup_with_timing(
    requested_port: Option<&str>,
    explicit_out: Option<&Path>,
    avrdude_path: Option<&Path>,
    timing: TimingConfig,
) -> Result<PathBuf> {
    run_backup_with_timing_and_options(requested_port, explicit_out, avrdude_path, timing, true)
}

pub fn run_backup_with_timing_and_options(
    requested_port: Option<&str>,
    explicit_out: Option<&Path>,
    avrdude_path: Option<&Path>,
    timing: TimingConfig,
    include_eeprom: bool,
) -> Result<PathBuf> {
    let m = i18n::msg();
    let avrdude = AvrdudeRunner::locate_and_verify(avrdude_path)?;
    let target_port = resolve_target_port(requested_port)?;

    println!("{}", m.cmd_backup_prechecks.replace("{port}", &target_port));
    let info = probe_and_arm_bootloader(&target_port, timing)?;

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

    let (eeprom_path_opt, eeprom_file_meta, eeprom_sha_meta) = if include_eeprom {
        let ee_path = eeprom::eeprom_backup_path_for(&backup_path);
        println!(
            "{}",
            m.cmd_backup_eeprom_reading
                .replace("{path}", &ee_path.display().to_string())
        );
        let ee_bytes = eeprom::dump_full_eeprom_keeping_bootloader(&target_port, &ee_path)?;
        let ee_sha = sha256_hex(&ee_bytes);
        let ee_name = ee_path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned());
        (Some(ee_path), ee_name, Some(ee_sha))
    } else {
        (None, None, None)
    };

    println!(
        "{}",
        m.cmd_backup_reading_flash
            .replace("{path}", &backup_path.display().to_string())
    );
    avrdude.read_flash(&target_port, &backup_path)?;

    let dumped_raw = read_intel_hex_file(&backup_path)?;
    let trimmed = strip_bootloader_and_trim_ff(&dumped_raw).to_vec();
    let clean_hex = encode_intel_hex(&trimmed)?;
    std::fs::write(&backup_path, clean_hex).with_context(|| {
        m.err_rewrite_backup
            .replace("{path}", &backup_path.display().to_string())
    })?;

    let meta_path = write_backup_metadata_with_eeprom(
        &backup_path,
        &info,
        &trimmed,
        eeprom_file_meta,
        eeprom_sha_meta.clone(),
    )?;
    let digest = sha256_hex(&trimmed);
    println!("{}", m.cmd_backup_done);
    println!(
        "{}",
        m.cmd_backup_file_line
            .replace("{path}", &backup_path.display().to_string())
    );
    if let (Some(ee_path), Some(ee_sha)) = (&eeprom_path_opt, &eeprom_sha_meta) {
        println!(
            "{}",
            m.cmd_backup_eeprom_line
                .replace("{path}", &ee_path.display().to_string())
                .replace("{size}", &eeprom::EEPROM_SIZE.to_string())
        );
        println!("{}", m.cmd_backup_eeprom_sha_line.replace("{sha}", ee_sha));
    } else {
        println!("{}", m.cmd_backup_eeprom_skip);
    }
    println!(
        "{}",
        m.cmd_backup_meta_line
            .replace("{path}", &meta_path.display().to_string())
    );
    println!(
        "{}",
        m.cmd_backup_size_line
            .replace("{trimmed}", &trimmed.len().to_string())
            .replace("{raw}", &dumped_raw.len().to_string())
    );
    println!("{}", m.cmd_backup_sha_line.replace("{sha}", &digest));

    if find_whitelisted_official(&trimmed).is_none() {
        println!(
            "{}",
            m.cmd_backup_unlisted_note
                .replace("{ver}", &version_tag)
                .replace("{size}", &trimmed.len().to_string())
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
    run_install_custom_with_timing(
        requested_port,
        avrdude_path,
        manifests,
        lang,
        TimingConfig::default(),
    )
}

pub fn run_install_custom_with_timing(
    requested_port: Option<&str>,
    avrdude_path: Option<&Path>,
    manifests: &[PatchManifest],
    lang: Lang,
    timing: TimingConfig,
) -> Result<()> {
    run_install_custom_with_config(
        requested_port,
        avrdude_path,
        manifests,
        lang,
        Path::new(DEFAULT_BACKUPS_DIR),
        timing,
    )
}

pub fn run_install_custom_with_config(
    requested_port: Option<&str>,
    avrdude_path: Option<&Path>,
    manifests: &[PatchManifest],
    lang: Lang,
    backup_dir: &Path,
    timing: TimingConfig,
) -> Result<()> {
    i18n::set_lang(lang);
    let m = i18n::msg();

    // Step 1/6 — Info & pre-checks
    let avrdude = AvrdudeRunner::locate_and_verify(avrdude_path)?;
    let target_port = resolve_target_port(requested_port)?;

    println!("{}", m.ic_step1.replace("{port}", &target_port));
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
            "{}",
            m.ic_already_patched.replace("{ver}", &current_ver_compact)
        );
    }

    let direct_patch = PatchManifest::find_by_source_version(manifests, &current_ver_compact);
    let via_update = OfficialUpdatePatch::find_by_source_version(&current_ver_compact)
        .filter(|u| PatchManifest::find_by_source_version(manifests, u.target_version).is_some());

    if let Some(u) = via_update {
        println!(
            "{}",
            m.ic_via_update_info
                .replace("{src}", u.source_version)
                .replace("{tgt}", u.target_version)
        );
    } else if direct_patch.is_none() {
        let sw_display = info
            .software_version
            .as_deref()
            .map(normalize_version)
            .unwrap_or_else(|| m.unknown_value.clone());
        println!("{}", m.ic_unsupported_warn.replace("{sw}", &sw_display));
        if timing.interactive_confirm && std::io::stdin().is_terminal() {
            println!(
                "\n{}",
                dialoguer::console::style(&m.ic_unsupported_dump_prompt).bold()
            );
            println!();
            let items = [m.no_label.as_str(), m.yes_label.as_str()];
            let idx = Select::new().items(&items).default(0).interact()?;
            let dump_anyway = idx == 1;
            if !dump_anyway {
                drop(session);
                bail!("{}", m.ic_unsupported_aborted.replace("{sw}", &sw_display));
            }
        } else {
            drop(session);
            bail!("{}", m.ic_unsupported_non_tty.replace("{sw}", &sw_display));
        }
    }

    let identity = info.to_auth_identity()?;
    let auth_code = compute_update_auth(&identity)?;

    // Step 2/6 — Bootloader & Flash read (backup + .meta.json receipt)
    println!("{}", m.ic_step2_arm);
    arm_and_prepare_bootloader(session, &auth_code, timing)?;

    let backup_path = build_timestamped_backup_path_in(
        backup_dir,
        if current_ver_compact.is_empty() {
            "unknown"
        } else {
            &current_ver_compact
        },
    );
    let eeprom_backup_path = eeprom::eeprom_backup_path_for(&backup_path);
    println!(
        "{}",
        m.cmd_backup_eeprom_reading
            .replace("{path}", &eeprom_backup_path.display().to_string())
    );
    let eeprom_bytes =
        eeprom::dump_full_eeprom_keeping_bootloader(&target_port, &eeprom_backup_path)?;
    let eeprom_file_name = eeprom_backup_path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned());
    let eeprom_sha = sha256_hex(&eeprom_bytes);

    println!(
        "{}",
        m.ic_step2_read
            .replace("{path}", &backup_path.display().to_string())
    );
    avrdude.read_flash(&target_port, &backup_path)?;
    let raw_bytes = read_intel_hex_file(&backup_path)?;
    let bytes = strip_bootloader_and_trim_ff(&raw_bytes).to_vec();
    let clean_hex = encode_intel_hex(&bytes)?;
    std::fs::write(&backup_path, clean_hex).with_context(|| {
        m.err_rewrite_backup
            .replace("{path}", &backup_path.display().to_string())
    })?;
    let meta_path = write_backup_metadata_with_eeprom(
        &backup_path,
        &info,
        &bytes,
        eeprom_file_name,
        Some(eeprom_sha),
    )?;
    println!(
        "{}",
        m.ic_step2_saved
            .replace("{path}", &backup_path.display().to_string())
            .replace("{size}", &bytes.len().to_string())
            .replace("{meta}", &meta_path.display().to_string())
    );

    // Step 3/6 — Intermediate bsdiff update to V01.19.02 if needed
    let base_bytes = if let Some(updater) = OfficialUpdatePatch::find_matching_source(&bytes) {
        println!(
            "{}",
            m.ic_step3_updating
                .replace("{src}", updater.source_version)
                .replace("{tgt}", updater.target_version)
        );
        let updated = updater.apply(&bytes)?;
        println!(
            "{}",
            m.ic_step3_updated
                .replace("{ver}", updater.target_version)
                .replace("{size}", &updated.len().to_string())
        );
        updated
    } else {
        println!("{}", m.ic_step3_skip);
        bytes
    };

    // Step 4/6 — Apply the custom patch in memory + double SHA-256 verification
    println!("{}", m.ic_step4_patching);
    let manifest = find_manifest_or_err(manifests, &base_bytes)?;
    println!(
        "{}",
        m.ic_step4_src_ok
            .replace("{src}", &manifest.source_version)
            .replace("{tgt}", &manifest.target_version)
    );
    let patched_bytes = manifest
        .apply(&base_bytes)
        .context(m.ic_step4_integrity_err.clone())?;
    println!(
        "{}",
        m.ic_step4_tgt_ok.replace("{sha}", &manifest.target_sha256)
    );

    let temp_hex_path = std::env::temp_dir().join(format!(
        "greenup_flash_patched_{}_{}_{}_{}.hex",
        manifest.target_version,
        Local::now().format("%Y%m%d_%H%M%S"),
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.subsec_nanos())
            .unwrap_or(0)
    ));
    let ihex_content = encode_intel_hex(&patched_bytes)?;
    std::fs::write(&temp_hex_path, ihex_content).with_context(|| {
        m.err_write_temp
            .replace("{path}", &temp_hex_path.display().to_string())
    })?;

    // Final confirmation right before the Flash write phase (steps 1 to 4 are 100% read-only/in-memory)
    if timing.interactive_confirm && std::io::stdin().is_terminal() {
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
                "{}",
                msg.ic_cancelled_backup_kept
                    .replace("{path}", &backup_path.display().to_string())
            );
            return Ok(());
        }
        println!();
    }

    // Step 5/6 — Post-reboot info, bootloader arming & Flash write via avrdude
    let write_result = (|| -> Result<()> {
        println!("{}", m.ic_step5_wait);
        let (session, pre_write_info) = wait_and_probe_with_spinner(&target_port, timing)?;
        ensure_idle_state_a(&pre_write_info)?;
        let write_auth = compute_update_auth(&pre_write_info.to_auth_identity()?)?;
        arm_and_prepare_bootloader(session, &write_auth, timing)?;

        println!("{}", m.ic_writing_flash);
        avrdude.write_flash(&target_port, &temp_hex_path)?;
        Ok(())
    })();

    let _ = std::fs::remove_file(&temp_hex_path);
    write_result?;

    // Step 6/6 — Post-flash validation
    println!("{}", m.ic_step6_wait);
    let (post_session, post_info) = wait_and_probe_with_spinner(&target_port, timing)?;
    drop(post_session);

    let active_ver = post_info
        .software_version
        .as_deref()
        .map(normalize_version)
        .unwrap_or_else(|| m.not_received.clone());
    let state_str = post_info.state.as_deref().unwrap_or(&m.not_received);

    println!();
    println!("====================================================");
    println!("{}", m.ic_done_title);
    println!("====================================================");
    println!("{}", m.ic_done_version.replace("{ver}", &active_ver));
    if let Some(about) = post_info.about.as_deref().filter(|s| !s.is_empty()) {
        println!("{}", m.ic_done_about.replace("{about}", about));
    }
    println!("{}", m.ic_done_state.replace("{state}", state_str));
    println!(
        "{}",
        m.ic_done_backup
            .replace("{path}", &backup_path.display().to_string())
    );
    println!("====================================================");

    Ok(())
}

pub fn run_flash(
    firmware_hex: &Path,
    requested_port: Option<&str>,
    avrdude_path: Option<&Path>,
    allow_unverified: bool,
) -> Result<()> {
    run_flash_with_timing(
        firmware_hex,
        requested_port,
        avrdude_path,
        allow_unverified,
        TimingConfig::default(),
    )
}

pub fn run_flash_with_timing(
    firmware_hex: &Path,
    requested_port: Option<&str>,
    avrdude_path: Option<&Path>,
    allow_unverified: bool,
    timing: TimingConfig,
) -> Result<()> {
    let m = i18n::msg();
    let avrdude = AvrdudeRunner::locate_and_verify(avrdude_path)?;

    println!(
        "{}",
        m.flash_validating
            .replace("{path}", &firmware_hex.display().to_string())
    );
    let raw = read_intel_hex_file(firmware_hex)?;
    let actual_sha = sha256_hex(&raw);
    println!(
        "{}",
        m.flash_size_sha
            .replace("{size}", &raw.len().to_string())
            .replace("{sha}", &actual_sha)
    );

    let prechecked_meta = precheck_firmware_before_connect(firmware_hex, &raw, allow_unverified)?;

    let target_port = resolve_target_port(requested_port)?;
    println!("{}", m.flash_connecting.replace("{port}", &target_port));
    let (session, info) = open_and_probe_with_spinner(&target_port)?;
    ensure_idle_state_a(&info)?;

    let trust = resolve_trust_with_board(&raw, prechecked_meta, &info, allow_unverified)?;
    match &trust {
        FirmwareTrust::Level1Whitelisted(official) => {
            println!(
                "{}",
                m.flash_level1_ok
                    .replace("{ver}", official.version)
                    .replace("{size}", &official.size.to_string())
            );
        }
        FirmwareTrust::Level2VerifiedBackup(meta) => {
            println!("{}", m.flash_level2_ok);
            println!(
                "{}",
                m.flash_level2_details
                    .replace("{sn}", &meta.serial_number)
                    .replace(
                        "{ver}",
                        meta.software_version.as_deref().unwrap_or(&m.unknown_value)
                    )
                    .replace("{created}", &meta.created_at)
            );
            println!("{}", m.flash_level2_sanity);
        }
        FirmwareTrust::Level3UnverifiedExpert { size, sha256 } => {
            println!(
                "{}",
                m.flash_level3_warn
                    .replace("{size}", &size.to_string())
                    .replace("{sha}", sha256)
            );
            if !timing.interactive_confirm || !std::io::stdin().is_terminal() {
                drop(session);
                bail!("{}", m.flash_level3_tty_required);
            }
            let confirmation: String = Input::new()
                .with_prompt(&m.flash_level3_prompt)
                .interact_text()?;
            if confirmation.trim() != "FLASH" {
                drop(session);
                bail!("{}", m.flash_level3_aborted);
            }
        }
    }

    let identity = info.to_auth_identity()?;
    let auth_code = compute_update_auth(&identity)?;
    println!("{}", m.flash_arming);
    arm_and_prepare_bootloader(session, &auth_code, timing)?;

    println!("{}", m.flash_writing);
    avrdude.write_flash(&target_port, firmware_hex)?;

    println!("{}", m.flash_waiting_reboot);
    let (post_session, post_info) = wait_and_probe_with_spinner(&target_port, timing)?;
    drop(post_session);

    let active_ver = post_info
        .software_version
        .as_deref()
        .map(normalize_version)
        .unwrap_or_else(|| m.not_received.clone());
    println!("{}", m.flash_done.replace("{ver}", &active_ver));
    if let Some(about) = post_info.about.as_deref().filter(|s| !s.is_empty()) {
        println!("{}", m.flash_done_about.replace("{about}", about));
    }

    Ok(())
}

pub fn run_rescue(
    firmware_hex: &Path,
    requested_port: Option<&str>,
    timeout: Duration,
    avrdude_path: Option<&Path>,
    allow_unverified: bool,
) -> Result<()> {
    run_rescue_with_timing(
        firmware_hex,
        requested_port,
        timeout,
        avrdude_path,
        allow_unverified,
        TimingConfig::default(),
    )
}

pub fn run_rescue_with_timing(
    firmware_hex: &Path,
    requested_port: Option<&str>,
    timeout: Duration,
    avrdude_path: Option<&Path>,
    allow_unverified: bool,
    timing: TimingConfig,
) -> Result<()> {
    let m = i18n::msg();
    let avrdude = AvrdudeRunner::locate_and_verify(avrdude_path)?;

    println!(
        "{}",
        m.flash_validating
            .replace("{path}", &firmware_hex.display().to_string())
    );
    let raw = read_intel_hex_file(firmware_hex)?;
    let actual_sha = sha256_hex(&raw);
    println!(
        "{}",
        m.flash_size_sha
            .replace("{size}", &raw.len().to_string())
            .replace("{sha}", &actual_sha)
    );

    let prechecked_meta = precheck_firmware_before_connect(firmware_hex, &raw, allow_unverified)?;
    let pre_trust = resolve_trust_offline(&raw, prechecked_meta.clone(), allow_unverified)?;
    match &pre_trust {
        FirmwareTrust::Level1Whitelisted(official) => {
            println!(
                "{}",
                m.flash_level1_ok
                    .replace("{ver}", official.version)
                    .replace("{size}", &official.size.to_string())
            );
        }
        FirmwareTrust::Level2VerifiedBackup(meta) => {
            println!("{}", m.rescue_level2_pending);
            println!(
                "{}",
                m.flash_level2_details
                    .replace("{sn}", &meta.serial_number)
                    .replace(
                        "{ver}",
                        meta.software_version.as_deref().unwrap_or(&m.unknown_value)
                    )
                    .replace("{created}", &meta.created_at)
            );
            println!("{}", m.flash_level2_sanity);
        }
        FirmwareTrust::Level3UnverifiedExpert { size, sha256 } => {
            println!(
                "{}",
                m.flash_level3_warn
                    .replace("{size}", &size.to_string())
                    .replace("{sha}", sha256)
            );
            if !timing.interactive_confirm || !std::io::stdin().is_terminal() {
                bail!("{}", m.flash_level3_tty_required);
            }
            let confirmation: String = Input::new()
                .with_prompt(&m.flash_level3_prompt)
                .interact_text()?;
            if confirmation.trim() != "FLASH" {
                bail!("{}", m.flash_level3_aborted);
            }
        }
    }

    let target_port = resolve_target_port(requested_port)?;

    println!();
    println!(
        "{}",
        m.rescue_instructions
            .replace("{port}", &target_port)
            .replace("{secs}", &timeout.as_secs().to_string())
    );

    let caught = with_spinner(
        &m.rescue_waiting_spinner.replace("{port}", &target_port),
        || bootloader_debug::catch_bootloader_and_read_identity(&target_port, timeout),
    )?;
    println!("{}", m.rescue_caught.replace("{sig}", &caught.signature));

    if let Some(ref ee) = caught.eeprom_identity {
        println!(
            "{}",
            m.rescue_eeprom_identity
                .replace("{ref}", ee.reference.as_deref().unwrap_or(&m.unknown_value))
                .replace(
                    "{sn}",
                    ee.serial_number.as_deref().unwrap_or(&m.unknown_value)
                )
                .replace(
                    "{hw}",
                    ee.hardware_version.as_deref().unwrap_or(&m.unknown_value)
                )
                .replace(
                    "{fw}",
                    ee.software_version.as_deref().unwrap_or(&m.unknown_value)
                )
                .replace(
                    "{prod}",
                    ee.week_year_production
                        .as_deref()
                        .unwrap_or(&m.unknown_value)
                )
        );
    } else {
        println!("{}", m.rescue_eeprom_unavailable);
    }

    if matches!(pre_trust, FirmwareTrust::Level2VerifiedBackup(_)) {
        if let Some(ref ee) = caught.eeprom_identity {
            let ee_board = ee.to_board_info(&target_port);
            match resolve_trust_with_board(&raw, prechecked_meta, &ee_board, allow_unverified) {
                Ok(FirmwareTrust::Level2VerifiedBackup(meta)) => {
                    println!(
                        "{}",
                        m.rescue_level2_eeprom_ok
                            .replace("{sn}", &meta.serial_number)
                    );
                }
                Ok(FirmwareTrust::Level3UnverifiedExpert { size, sha256 }) => {
                    println!(
                        "{}",
                        m.flash_level3_warn
                            .replace("{size}", &size.to_string())
                            .replace("{sha}", &sha256)
                    );
                    if !timing.interactive_confirm || !std::io::stdin().is_terminal() {
                        bootloader_debug::leave_bootloader_best_effort(&target_port);
                        bail!("{}", m.flash_level3_tty_required);
                    }
                    let confirmation: String = Input::new()
                        .with_prompt(&m.flash_level3_prompt)
                        .interact_text()?;
                    if confirmation.trim() != "FLASH" {
                        bootloader_debug::leave_bootloader_best_effort(&target_port);
                        bail!("{}", m.flash_level3_aborted);
                    }
                }
                Ok(FirmwareTrust::Level1Whitelisted(_)) => {}
                Err(err) => {
                    bootloader_debug::leave_bootloader_best_effort(&target_port);
                    return Err(err);
                }
            }
        } else {
            println!("{}", m.rescue_level2_ok);
        }
    }

    println!("{}", m.flash_writing);
    avrdude.write_flash(&target_port, firmware_hex)?;

    println!("{}", m.flash_waiting_reboot);
    let (post_session, post_info) = wait_and_probe_with_spinner(&target_port, timing)?;
    drop(post_session);

    let active_ver = post_info
        .software_version
        .as_deref()
        .map(normalize_version)
        .unwrap_or_else(|| m.not_received.clone());
    println!("{}", m.rescue_done.replace("{ver}", &active_ver));
    if let Some(about) = post_info.about.as_deref().filter(|s| !s.is_empty()) {
        println!("{}", m.flash_done_about.replace("{about}", about));
    }

    Ok(())
}

pub fn run_restore_eeprom(
    eeprom_file: &Path,
    requested_port: Option<&str>,
    rescue: bool,
    timeout: Duration,
    allow_mismatch: bool,
) -> Result<()> {
    run_restore_eeprom_with_timing(
        eeprom_file,
        requested_port,
        rescue,
        timeout,
        allow_mismatch,
        Path::new(DEFAULT_BACKUPS_DIR),
        TimingConfig::default(),
    )
}

pub fn run_restore_eeprom_with_timing(
    eeprom_file: &Path,
    requested_port: Option<&str>,
    rescue: bool,
    timeout: Duration,
    allow_mismatch: bool,
    backup_dir: &Path,
    timing: TimingConfig,
) -> Result<()> {
    let m = i18n::msg();

    println!(
        "{}",
        m.eeprom_loading
            .replace("{path}", &eeprom_file.display().to_string())
    );
    let target_data = eeprom::load_eeprom_file(eeprom_file)?;
    let target_sha = sha256_hex(&target_data);
    println!(
        "{}",
        m.eeprom_file_info
            .replace("{size}", &target_data.len().to_string())
            .replace("{sha}", &target_sha)
    );

    let target_id = bootloader_debug::parse_eeprom_board_identity(&target_data);
    if let Some(ref ee) = target_id {
        println!(
            "{}",
            m.eeprom_file_identity
                .replace("{ref}", ee.reference.as_deref().unwrap_or(&m.unknown_value))
                .replace(
                    "{sn}",
                    ee.serial_number.as_deref().unwrap_or(&m.unknown_value)
                )
                .replace(
                    "{hw}",
                    ee.hardware_version.as_deref().unwrap_or(&m.unknown_value)
                )
                .replace(
                    "{fw}",
                    ee.software_version.as_deref().unwrap_or(&m.unknown_value)
                )
                .replace(
                    "{prod}",
                    ee.week_year_production
                        .as_deref()
                        .unwrap_or(&m.unknown_value)
                )
        );
    } else {
        println!("{}", m.eeprom_file_blank_warn);
    }

    let target_port = resolve_target_port(requested_port)?;

    let (mut port, sig) = if rescue {
        println!();
        println!(
            "{}",
            m.rescue_instructions
                .replace("{port}", &target_port)
                .replace("{secs}", &timeout.as_secs().to_string())
        );
        with_spinner(
            &m.rescue_waiting_spinner.replace("{port}", &target_port),
            || eeprom::open_and_catch_bootloader(&target_port, timeout),
        )?
    } else {
        let _info = probe_and_arm_bootloader(&target_port, timing)?;
        eeprom::open_and_catch_bootloader(&target_port, Duration::from_secs(5))?
    };
    println!("{}", m.rescue_caught.replace("{sig}", &sig));

    let mut seq: u8 = 2;
    println!("{}", m.eeprom_reading_current);
    let current_data = match bootloader_debug::read_eeprom_bytes(
        &mut port,
        &mut seq,
        0,
        bootloader_debug::ATMEGA2560_EEPROM_SIZE,
    ) {
        Ok(bytes) => bytes,
        Err(err) => {
            eeprom::leave_bootloader(&mut port, &mut seq);
            return Err(err);
        }
    };

    let current_id = bootloader_debug::parse_eeprom_board_identity(&current_data);
    if let Some(ref ee) = current_id {
        println!(
            "{}",
            m.eeprom_current_identity
                .replace("{ref}", ee.reference.as_deref().unwrap_or(&m.unknown_value))
                .replace(
                    "{sn}",
                    ee.serial_number.as_deref().unwrap_or(&m.unknown_value)
                )
                .replace(
                    "{hw}",
                    ee.hardware_version.as_deref().unwrap_or(&m.unknown_value)
                )
                .replace(
                    "{fw}",
                    ee.software_version.as_deref().unwrap_or(&m.unknown_value)
                )
                .replace(
                    "{prod}",
                    ee.week_year_production
                        .as_deref()
                        .unwrap_or(&m.unknown_value)
                )
        );
    } else {
        println!("{}", m.eeprom_current_blank);
    }

    // Cross-check hardware identity before touching EEPROM
    if let (Some(cur_ee), Some(tgt_ee)) = (&current_id, &target_id)
        && let Err(diffs) = eeprom::check_eeprom_identity_match(cur_ee, tgt_ee)
    {
        let details = diffs.join(", ");
        if allow_mismatch {
            eprintln!(
                "{}",
                m.eeprom_mismatch_allowed.replace("{details}", &details)
            );
        } else {
            eprintln!("{}", m.eeprom_mismatch_warn.replace("{details}", &details));
            if !timing.interactive_confirm || !std::io::stdin().is_terminal() {
                eeprom::leave_bootloader(&mut port, &mut seq);
                bail!(
                    "{}",
                    m.eeprom_mismatch_tty_required
                        .replace("{details}", &details)
                );
            }
            let confirmation: String = Input::new()
                .with_prompt(&m.eeprom_mismatch_prompt)
                .interact_text()?;
            if confirmation.trim() != "RESTORE" {
                eeprom::leave_bootloader(&mut port, &mut seq);
                bail!("{}", m.eeprom_mismatch_aborted);
            }
        }
    }

    // Always save a pre-restore safety backup before modifying EEPROM
    let ts = Local::now().format("%Y%m%d_%H%M%S");
    let pre_backup_path = backup_dir.join(format!("eeprom_pre_restore_{ts}.eeprom.hex"));
    if let Err(err) = eeprom::write_eeprom_ihex(&pre_backup_path, &current_data) {
        eeprom::leave_bootloader(&mut port, &mut seq);
        return Err(err);
    }
    let pre_sha = sha256_hex(&current_data);
    println!(
        "{}",
        m.eeprom_pre_backup_saved
            .replace("{path}", &pre_backup_path.display().to_string())
            .replace("{sha}", &pre_sha)
    );

    // Check if anything actually differs
    let diff_count: usize = current_data
        .iter()
        .zip(target_data.iter())
        .filter(|(a, b)| a != b)
        .count();
    if diff_count == 0 {
        println!("{}", m.eeprom_already_identical);
        eeprom::leave_bootloader(&mut port, &mut seq);
        return Ok(());
    }

    println!(
        "{}",
        m.eeprom_writing_diff
            .replace("{count}", &diff_count.to_string())
    );
    let written = match eeprom::write_eeprom_diff(&mut port, &mut seq, &current_data, &target_data)
    {
        Ok(n) => n,
        Err(err) => {
            eeprom::leave_bootloader(&mut port, &mut seq);
            return Err(err);
        }
    };

    println!("{}", m.eeprom_verifying);
    let readback = match bootloader_debug::read_eeprom_bytes(
        &mut port,
        &mut seq,
        0,
        bootloader_debug::ATMEGA2560_EEPROM_SIZE,
    ) {
        Ok(bytes) => bytes,
        Err(err) => {
            eeprom::leave_bootloader(&mut port, &mut seq);
            return Err(err);
        }
    };
    eeprom::leave_bootloader(&mut port, &mut seq);
    drop(port);

    let readback_sha = sha256_hex(&readback);
    if readback_sha != target_sha {
        bail!(
            "{}",
            m.eeprom_verify_mismatch
                .replace("{expected}", &target_sha)
                .replace("{actual}", &readback_sha)
                .replace("{backup}", &pre_backup_path.display().to_string())
        );
    }

    println!(
        "{}",
        m.eeprom_restore_done
            .replace("{written}", &written.to_string())
            .replace("{sha}", &readback_sha)
    );

    Ok(())
}

fn probe_and_arm_bootloader(target_port: &str, timing: TimingConfig) -> Result<BoardInfo> {
    let m = i18n::msg();
    let (session, info) = open_and_probe_with_spinner(target_port)?;
    ensure_idle_state_a(&info)?;

    let identity = info.to_auth_identity()?;
    let auth_code = compute_update_auth(&identity)?;
    println!("{}", m.flash_arming);
    arm_and_prepare_bootloader(session, &auth_code, timing)?;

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
    with_spinner(&i18n::msg().spinner_probe, || {
        let mut session = SerialSession::open(target_port)?;
        let info = session.probe_board_info()?;
        Ok((session, info))
    })
}

fn wait_and_probe_with_spinner(
    target_port: &str,
    timing: TimingConfig,
) -> Result<(SerialSession, BoardInfo)> {
    with_spinner(&i18n::msg().spinner_wait_probe, || {
        let mut session = wait_for_board_ready(target_port, timing)?;
        let info = session.probe_board_info()?;
        Ok((session, info))
    })
}

/// Arms the bootloader (`UpdateCodeOK` + `0x1B`), waits for the watchdog window,
/// sends `0x00` + a delay to synchronize the STK500v2 bootloader, then releases the serial port.
fn arm_and_prepare_bootloader(
    mut session: SerialSession,
    auth_code: &str,
    timing: TimingConfig,
) -> Result<()> {
    let m = i18n::msg();
    with_spinner(&m.spinner_arm_auth, || session.arm_bootloader(auth_code))?;
    println!("{}", m.bootloader_armed);
    wait_for_bootloader_boot(timing.bootloader_boot_wait);
    session.send_bytes(&[0x00])?;
    if !timing.wake_settle.is_zero() {
        std::thread::sleep(timing.wake_settle);
    }
    drop(session);
    Ok(())
}

fn wait_for_bootloader_boot(total: Duration) {
    let steps = (total.as_millis() / 100) as u64;
    if steps == 0 {
        if !total.is_zero() {
            std::thread::sleep(total);
        }
        return;
    }
    let pb = ProgressBar::new(steps);
    pb.set_style(
        ProgressStyle::with_template(&i18n::msg().bootloader_progress)
            .unwrap_or_else(|_| ProgressStyle::default_bar())
            .progress_chars("##-"),
    );
    for _ in 0..steps {
        std::thread::sleep(Duration::from_millis(100));
        pb.inc(1);
    }
    pb.finish_and_clear();
}

fn wait_for_board_ready(port: &str, timing: TimingConfig) -> Result<SerialSession> {
    if !timing.post_flash_initial_wait.is_zero() {
        std::thread::sleep(timing.post_flash_initial_wait);
    }
    let deadline = Instant::now() + timing.post_flash_probe_timeout;

    while Instant::now() < deadline {
        if let Ok(mut session) = SerialSession::open(port) {
            let _ = session.send_supervisor_handshake_with_delay(timing.handshake_settle);
            if let Ok(Some(true)) = session.query_until(
                &greenup_protocol::Command::Ping,
                Duration::from_millis(800),
                |_, ev| matches!(ev, greenup_protocol::ProtocolEvent::Pong).then_some(true),
            ) {
                return Ok(session);
            }
        }
        std::thread::sleep(timing.poll_retry_delay);
    }

    bail!(
        "{}",
        i18n::msg()
            .err_board_reboot_timeout
            .replace("{port}", port)
            .replace(
                "{secs}",
                &timing.post_flash_probe_timeout.as_secs().to_string()
            )
    )
}

fn ensure_idle_state_a(info: &BoardInfo) -> Result<()> {
    if !info.is_idle_state_a() {
        let m = i18n::msg();
        let state = info.state.as_deref().unwrap_or(&m.unknown_value);
        bail!("{}", m.err_not_idle_state_a.replace("{state}", state));
    }
    Ok(())
}

fn resolve_target_port(requested_port: Option<&str>) -> Result<String> {
    match requested_port {
        Some(p) if !p.trim().is_empty() => Ok(p.trim().to_string()),
        _ => {
            let detected = list_serial_ports();
            if detected.is_empty() {
                bail!("{}", i18n::msg().err_no_serial_port);
            }
            let (candidate, _) = discover_candidate_ports(None, None);
            Ok(candidate)
        }
    }
}

fn build_timestamped_backup_path(version_tag: &str) -> PathBuf {
    build_timestamped_backup_path_in(Path::new(DEFAULT_BACKUPS_DIR), version_tag)
}

fn build_timestamped_backup_path_in(dir: &Path, version_tag: &str) -> PathBuf {
    let ts = Local::now().format("%Y%m%d_%H%M%S");
    dir.join(format!("backup_{version_tag}_{ts}.hex"))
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
                "V{} ({} B, SHA-256 {})",
                m.source_version, m.source_size, m.source_sha256
            )
        })
        .collect();
    bail!(
        "{}",
        i18n::msg()
            .err_no_matching_patch
            .replace("{known}", &known.join("\n  - "))
    );
}

fn print_board_info(info: &BoardInfo, manifests: &[PatchManifest]) {
    let m = i18n::msg();
    let not_received = m.not_received.as_str();
    fn display_opt<'a>(opt: &'a Option<String>, fallback: &'a str) -> &'a str {
        opt.as_deref().unwrap_or(fallback)
    }

    let sw_display = info
        .software_version
        .as_deref()
        .map(normalize_version)
        .unwrap_or_else(|| not_received.to_string());
    let hw_display = info
        .hardware_version
        .as_deref()
        .map(normalize_version)
        .unwrap_or_else(|| not_received.to_string());

    println!();
    println!("{}", m.info_title);
    println!("{}", m.info_port.replace("{port}", &info.port));
    println!(
        "{}",
        m.info_ping.replace(
            "{status}",
            if info.ping_ok {
                &m.info_ping_ok
            } else {
                &m.info_ping_fail
            }
        )
    );
    println!("{}", m.info_sw.replace("{sw}", &sw_display));
    if let Some(about) = info.about.as_deref().filter(|s| !s.is_empty()) {
        println!("{}", m.info_about.replace("{about}", about));
    }
    println!("{}", m.info_hw.replace("{hw}", &hw_display));
    println!(
        "{}",
        m.info_ref
            .replace("{ref}", display_opt(&info.reference, not_received))
    );
    println!(
        "{}",
        m.info_sn
            .replace("{sn}", display_opt(&info.serial_number, not_received))
    );
    println!(
        "{}",
        m.info_prod.replace(
            "{prod}",
            display_opt(&info.week_year_production, not_received)
        )
    );
    println!(
        "{}",
        m.info_state
            .replace("{state}", display_opt(&info.state, not_received))
            .replace(
                "{detail}",
                if info.is_idle_state_a() {
                    &m.info_state_idle
                } else {
                    &m.info_state_busy
                }
            )
    );
    println!(
        "{}",
        m.info_error_code
            .replace("{err}", display_opt(&info.error_code, not_received))
    );

    println!();
    match info.software_version.as_deref() {
        Some(sw) => {
            let compact = compact_version(sw);
            if let Some(manifest) = PatchManifest::find_by_source_version(manifests, sw) {
                println!(
                    "{}",
                    m.info_compat_direct
                        .replace("{src}", &manifest.source_version)
                        .replace("{tgt}", &manifest.target_version)
                        .replace("{count}", &manifest.segment_count.to_string())
                );
            } else if let Some(updater) = OfficialUpdatePatch::find_by_source_version(sw) {
                if let Some(manifest) =
                    PatchManifest::find_by_source_version(manifests, updater.target_version)
                {
                    println!(
                        "{}",
                        m.info_compat_via_update
                            .replace("{usrc}", updater.source_version)
                            .replace("{utgt}", updater.target_version)
                            .replace("{psrc}", &manifest.source_version)
                            .replace("{ptgt}", &manifest.target_version)
                            .replace("{count}", &manifest.segment_count.to_string())
                    );
                } else {
                    println!(
                        "{}",
                        m.info_compat_official_update
                            .replace("{src}", updater.source_version)
                            .replace("{tgt}", updater.target_version)
                    );
                }
            } else if manifests.iter().any(|m| m.target_version == compact) {
                println!(
                    "{}",
                    m.info_compat_already_custom.replace("{sw}", &sw_display)
                );
            } else {
                println!("{}", m.info_compat_none.replace("{sw}", &sw_display));
            }
        }
        None => {
            println!("{}", m.info_compat_no_sw);
        }
    }
}
