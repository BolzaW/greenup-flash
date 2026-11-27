use clap::ValueEnum;
use serde::Deserialize;

const LOCALE_FR: &str = include_str!("../locales/fr.json");
const LOCALE_EN: &str = include_str!("../locales/en.json");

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

/// Catalogue typé des textes de l'interface (chargé depuis `locales/fr.json` ou `locales/en.json`).
#[derive(Debug, Clone, Deserialize)]
pub struct Messages {
    pub banner_title: String,
    pub banner_embedded_patches: String,
    pub banner_patch_line: String,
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
    pub menu_patch: String,
    pub menu_update: String,
    pub menu_language: String,
    pub menu_quit: String,
    pub yes_label: String,
    pub no_label: String,

    pub goodbye: String,
    pub error_prefix: String,
    pub press_enter: String,
    pub cancelled: String,
    pub install_custom_cancelled: String,
    pub flash_cancelled: String,
    pub selection_cancelled: String,
    pub update_not_implemented: String,

    pub backup_confirm: String,

    pub install_custom_use_existing_hex: String,
    pub install_custom_select_source_hex: String,
    pub install_custom_summary_title: String,
    pub install_custom_summary_port: String,
    pub install_custom_summary_source_file: String,
    pub install_custom_summary_source_dump: String,
    pub install_custom_summary_checks: String,
    pub install_custom_confirm: String,

    pub flash_select_hex: String,
    pub flash_summary_title: String,
    pub flash_summary_file: String,
    pub flash_summary_port: String,
    pub flash_confirm: String,

    pub patch_select_hex: String,
    pub patch_output_prompt: String,

    pub port_prompt: String,
    pub port_prompt_none: String,
    pub port_refresh: String,
    pub port_manual: String,
    pub port_manual_prompt: String,
    pub back_to_menu: String,

    pub hex_manual: String,
    pub hex_manual_prompt: String,

    pub language_prompt: String,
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
