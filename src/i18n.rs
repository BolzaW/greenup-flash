use std::sync::OnceLock;
use std::sync::atomic::{AtomicU8, Ordering};

use clap::ValueEnum;
use serde::Deserialize;

const LOCALE_FR: &str = include_str!("../locales/fr.json");
const LOCALE_EN: &str = include_str!("../locales/en.json");

static CURRENT_LANG: AtomicU8 = AtomicU8::new(0); // 0 = Fr, 1 = En
static MSG_FR: OnceLock<Messages> = OnceLock::new();
static MSG_EN: OnceLock<Messages> = OnceLock::new();

/// Langues supportées par l'interface interactive de `greenup-flash`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum Lang {
    Fr,
    En,
}

impl Lang {
    /// Détecte automatiquement la langue préférée à partir des variables d'environnement OS.
    pub fn detect_system() -> Self {
        for var in ["LC_ALL", "LC_MESSAGES", "LANG"] {
            if let Ok(val) = std::env::var(var)
                && let Some(lang) = Self::from_locale_str(&val)
            {
                return lang;
            }
        }
        // Repli par défaut sur le français si aucune variable POSIX n'est définie (ex. Windows)
        Self::Fr
    }

    /// Parse une chaîne de locale POSIX/BCP-47 (ex: `"fr_FR.UTF-8"`, `"en-US"`).
    pub fn from_locale_str(locale: &str) -> Option<Self> {
        let lower = locale.trim().to_ascii_lowercase();
        if lower.is_empty() || lower == "c" || lower == "posix" {
            return None;
        }
        if lower.starts_with("fr") {
            Some(Self::Fr)
        } else if lower.starts_with("en") {
            Some(Self::En)
        } else {
            None
        }
    }

    pub fn toggle(self) -> Self {
        match self {
            Self::Fr => Self::En,
            Self::En => Self::Fr,
        }
    }
}

/// Définit la langue active pour l'ensemble des messages et erreurs de l'application.
pub fn set_lang(lang: Lang) {
    let val = match lang {
        Lang::Fr => 0,
        Lang::En => 1,
    };
    CURRENT_LANG.store(val, Ordering::Relaxed);
}

/// Retourne la langue active.
pub fn current_lang() -> Lang {
    match CURRENT_LANG.load(Ordering::Relaxed) {
        1 => Lang::En,
        _ => Lang::Fr,
    }
}

/// Retourne le catalogue de messages correspondant à la langue active (chargé une seule fois).
pub fn msg() -> &'static Messages {
    match current_lang() {
        Lang::Fr => MSG_FR.get_or_init(|| Messages::load(Lang::Fr)),
        Lang::En => MSG_EN.get_or_init(|| Messages::load(Lang::En)),
    }
}

/// Catalogue typé des textes de l'interface (chargé depuis `locales/fr.json` ou `locales/en.json`).
#[derive(Debug, Clone, Deserialize)]
pub struct Messages {
    pub banner_title: String,
    pub banner_wizard_label: String,
    pub banner_subtitle: String,
    pub banner_embedded_patches: String,
    pub banner_patch_line: String,
    pub banner_embedded_updates: String,
    pub banner_update_line: String,
    pub banner_safety_1: String,
    pub banner_safety_2: String,
    pub banner_avrdude_ok: String,
    pub banner_avrdude_too_old: String,
    pub banner_avrdude_missing: String,
    pub banner_avrdude_unknown: String,

    pub main_prompt: String,
    pub menu_install_custom: String,
    pub menu_info: String,
    pub menu_backup: String,
    pub menu_flash: String,
    pub menu_rescue: String,
    pub menu_patch: String,
    pub menu_update: String,
    pub menu_language: String,
    pub menu_debug: String,
    pub menu_quit: String,
    pub yes_label: String,
    pub no_label: String,

    pub goodbye: String,
    pub error_prefix: String,
    pub press_enter: String,
    pub cancelled: String,
    pub install_custom_cancelled: String,
    pub flash_cancelled: String,
    pub rescue_cancelled: String,
    pub selection_cancelled: String,

    pub backup_confirm: String,

    pub install_custom_summary_title: String,
    pub install_custom_summary_port: String,
    pub install_custom_summary_pipeline: String,
    pub install_custom_summary_checks: String,
    pub install_custom_confirm: String,

    pub flash_select_hex: String,
    pub flash_summary_title: String,
    pub flash_summary_file: String,
    pub flash_summary_port: String,
    pub flash_confirm: String,

    pub patch_select_hex: String,
    pub patch_output_prompt: String,

    pub update_select_hex: String,
    pub update_output_prompt: String,

    pub port_prompt: String,
    pub port_prompt_none: String,
    pub port_refresh: String,
    pub port_manual: String,
    pub port_manual_prompt: String,
    pub back_to_menu: String,

    pub hex_manual: String,
    pub hex_manual_prompt: String,

    pub language_prompt: String,

    // Generic / common tokens
    pub unknown_value: String,
    pub not_received: String,

    // `update` command
    pub cmd_update_reading: String,
    pub cmd_update_decoded: String,
    pub cmd_update_no_match: String,
    pub cmd_update_supported_item: String,
    pub cmd_update_applying: String,
    pub cmd_update_done: String,
    pub cmd_update_source_line: String,
    pub cmd_update_target_line: String,
    pub cmd_update_output_line: String,
    pub cmd_update_note_line: String,

    // `patch` command
    pub cmd_patch_reading: String,
    pub cmd_patch_decoded: String,
    pub cmd_patch_recognized: String,
    pub cmd_patch_apply_err: String,
    pub cmd_patch_done: String,
    pub cmd_patch_source_line: String,
    pub cmd_patch_target_line: String,
    pub cmd_patch_output_line: String,

    // `info` command & board display
    pub cmd_info_connecting: String,
    pub info_title: String,
    pub info_port: String,
    pub info_ping: String,
    pub info_ping_ok: String,
    pub info_ping_fail: String,
    pub info_sw: String,
    pub info_about: String,
    pub info_hw: String,
    pub info_ref: String,
    pub info_sn: String,
    pub info_prod: String,
    pub info_state: String,
    pub info_state_idle: String,
    pub info_state_busy: String,
    pub info_error_code: String,
    pub info_compat_direct: String,
    pub info_compat_via_update: String,
    pub info_compat_official_update: String,
    pub info_compat_already_custom: String,
    pub info_compat_none: String,
    pub info_compat_no_sw: String,

    // `backup` command
    pub cmd_backup_prechecks: String,
    pub cmd_backup_reading_flash: String,
    pub cmd_backup_done: String,
    pub cmd_backup_file_line: String,
    pub cmd_backup_meta_line: String,
    pub cmd_backup_size_line: String,
    pub cmd_backup_sha_line: String,
    pub cmd_backup_unlisted_note: String,

    // `install-custom` command
    pub ic_step1: String,
    pub ic_already_patched: String,
    pub ic_via_update_info: String,
    pub ic_unsupported_warn: String,
    pub ic_unsupported_dump_prompt: String,
    pub ic_unsupported_aborted: String,
    pub ic_unsupported_non_tty: String,
    pub ic_step2_arm: String,
    pub ic_step2_read: String,
    pub ic_step2_saved: String,
    pub ic_step3_updating: String,
    pub ic_step3_updated: String,
    pub ic_step3_skip: String,
    pub ic_step4_patching: String,
    pub ic_step4_src_ok: String,
    pub ic_step4_integrity_err: String,
    pub ic_step4_tgt_ok: String,
    pub ic_cancelled_backup_kept: String,
    pub ic_step5_wait: String,
    pub ic_writing_flash: String,
    pub ic_step6_wait: String,
    pub ic_done_title: String,
    pub ic_done_version: String,
    pub ic_done_about: String,
    pub ic_done_state: String,
    pub ic_done_backup: String,

    // `flash` command
    pub flash_validating: String,
    pub flash_size_sha: String,
    pub flash_connecting: String,
    pub flash_level1_ok: String,
    pub flash_level2_ok: String,
    pub flash_level2_details: String,
    pub flash_level2_sanity: String,
    pub flash_level3_warn: String,
    pub flash_level3_tty_required: String,
    pub flash_level3_prompt: String,
    pub flash_level3_aborted: String,
    pub flash_arming: String,
    pub flash_writing: String,
    pub flash_waiting_reboot: String,
    pub flash_done: String,
    pub flash_done_about: String,

    // `rescue` command
    pub rescue_summary_title: String,
    pub rescue_summary_note: String,
    pub rescue_confirm: String,
    pub rescue_level2_ok: String,
    pub rescue_instructions: String,
    pub rescue_waiting_spinner: String,
    pub rescue_caught: String,
    pub rescue_timeout: String,
    pub rescue_done: String,

    // Spinners, progress, common errors
    pub spinner_probe: String,
    pub spinner_wait_probe: String,
    pub spinner_arm_auth: String,
    pub bootloader_armed: String,
    pub bootloader_progress: String,
    pub err_parent_dir: String,
    pub err_write_file: String,
    pub err_rewrite_backup: String,
    pub err_write_temp: String,
    pub err_board_reboot_timeout: String,
    pub err_not_idle_state_a: String,
    pub err_no_serial_port: String,
    pub err_no_matching_patch: String,

    // `avrdude` module
    pub avrdude_exec_fail: String,
    pub avrdude_not_avrdude: String,
    pub avrdude_exec_install_hint: String,
    pub avrdude_too_old: String,
    pub avrdude_mkdir_fail: String,
    pub avrdude_reading_warn: String,
    pub avrdude_read_launch_fail: String,
    pub avrdude_read_fail_code: String,
    pub avrdude_read_missing_file: String,
    pub avrdude_read_empty_file: String,
    pub avrdude_hex_not_found: String,
    pub avrdude_writing_warn: String,
    pub avrdude_write_launch_fail: String,
    pub avrdude_write_fail_code: String,
    pub avrdude_write_no_verified: String,
    pub avrdude_not_found_at_path: String,

    // `firmware_trust` module
    pub trust_bootloader_protected: String,
    pub trust_invalid_size: String,
    pub trust_invalid_reset_vector: String,
    pub trust_missing_marker: String,
    pub trust_meta_mismatch_ignored: String,
    pub trust_meta_mismatch_err: String,
    pub trust_unapproved_err: String,
    pub trust_level2_fallback: String,
    pub trust_not_approved_l1_l2: String,
    pub trust_sn_mismatch: String,
    pub trust_hw_mismatch: String,

    // `serial_client` module
    pub serial_auth_rejected: String,
    pub serial_auth_timeout: String,
    pub serial_port_in_use: String,
}

impl Messages {
    /// Charge le catalogue embarqué pour la langue demandée.
    pub fn load(lang: Lang) -> Self {
        let raw = match lang {
            Lang::Fr => LOCALE_FR,
            Lang::En => LOCALE_EN,
        };
        serde_json::from_str(raw).expect("embedded locale JSON must match Messages schema")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_locales_parse_cleanly() {
        let fr = Messages::load(Lang::Fr);
        let en = Messages::load(Lang::En);
        assert!(!fr.banner_title.is_empty());
        assert!(!en.banner_title.is_empty());
        assert_ne!(fr.menu_quit, en.menu_quit);
        assert_ne!(fr.cmd_info_connecting, en.cmd_info_connecting);
        assert_ne!(fr.avrdude_reading_warn, en.avrdude_reading_warn);
    }

    #[test]
    fn parses_locale_strings() {
        assert_eq!(Lang::from_locale_str("fr_FR.UTF-8"), Some(Lang::Fr));
        assert_eq!(Lang::from_locale_str("en_US.UTF-8"), Some(Lang::En));
        assert_eq!(Lang::from_locale_str("C"), None);
        assert_eq!(Lang::from_locale_str("POSIX"), None);
        assert_eq!(Lang::Fr.toggle(), Lang::En);
        assert_eq!(Lang::En.toggle(), Lang::Fr);
    }
}
