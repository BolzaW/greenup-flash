use std::path::PathBuf;

use clap::{Parser, Subcommand};

use crate::i18n::Lang;

/// Sauvegarde, patch en mémoire et flash sécurisé des bornes Legrand Green'up Premium (ATmega2560).
///
/// Lancé sans sous-commande dans un terminal interactif, démarre l'assistant guidé à choix multiples.
#[derive(Debug, Parser)]
#[command(
    name = "greenup-flash",
    version,
    about = "Sauvegarde, patch différentiel sans binaire propriétaire et flash sécurisé pour bornes Green'up Premium",
    propagate_version = true
)]
pub struct Cli {
    /// Langue de l'interface interactive (fr ou en). Détectée automatiquement si omise.
    #[arg(long, value_enum, global = true)]
    pub lang: Option<Lang>,

    /// Active le menu de diagnostic bootloader STK500v2 dans l'assistant interactif
    #[arg(long, global = true)]
    pub debug: bool,

    #[command(subcommand)]
    pub command: Option<Commands>,
}

#[derive(Debug, Subcommand)]
pub enum Commands {
    /// Détecte la borne, lit ses versions/états et vérifie si un patch compatible est embarqué
    Info {
        /// Port série de la borne (ex: COM3, /dev/ttyACM0). Auto-détecté si omis.
        #[arg(short, long)]
        port: Option<String>,
    },

    /// Passe en bootloader et sauvegarde la Flash actuelle via avrdude dans ./backups/
    Backup {
        /// Port série de la borne (ex: COM3, /dev/ttyACM0). Auto-détecté si omis.
        #[arg(short, long)]
        port: Option<String>,

        /// Chemin de sortie explicite pour le fichier .hex sauvegardé
        #[arg(short, long)]
        out: Option<PathBuf>,

        /// Chemin explicite vers l'exécutable avrdude
        #[arg(long)]
        avrdude_path: Option<PathBuf>,
    },

    /// Pipeline complet : info -> bootloader -> lecture -> update si nécessaire -> patch -> info -> bootloader -> flash
    InstallCustom {
        /// Port série de la borne (ex: COM3, /dev/ttyACM0). Auto-détecté si omis.
        #[arg(short, long)]
        port: Option<String>,

        /// Chemin explicite vers l'exécutable avrdude
        #[arg(long)]
        avrdude_path: Option<PathBuf>,
    },

    /// Flash un firmware Intel HEX autorisé (liste blanche ou backup .meta.json vérifié) sur la borne
    Flash {
        /// Chemin du fichier .hex autorisé à flasher
        firmware_hex: PathBuf,

        /// Port série de la borne (ex: COM3, /dev/ttyACM0). Auto-détecté si omis.
        #[arg(short, long)]
        port: Option<String>,

        /// Chemin explicite vers l'exécutable avrdude
        #[arg(long)]
        avrdude_path: Option<PathBuf>,

        /// [EXPERT CLI] Autorise le flash d'un binaire hors whitelist/sans .meta.json (après contrôles AVR/Legrand et confirmation explicite)
        #[arg(long)]
        allow_unverified: bool,
    },

    /// [URGENCE] Attrape le bootloader STK500v2 au démarrage à froid (disjoncteur OFF->ON) et flashe sans UpdateAuth
    Rescue {
        /// Chemin du fichier .hex autorisé à flasher (officiel ou backup .meta.json)
        firmware_hex: PathBuf,

        /// Port série de la borne (ex: COM3, /dev/ttyUSB0). Auto-détecté si omis.
        #[arg(short, long)]
        port: Option<String>,

        /// Durée maximale d'attente du bootloader au démarrage, en secondes (défaut : 60)
        #[arg(long, default_value_t = 60)]
        timeout: u64,

        /// Chemin explicite vers l'exécutable avrdude
        #[arg(long)]
        avrdude_path: Option<PathBuf>,

        /// [EXPERT CLI] Autorise le flash d'un binaire hors whitelist/sans .meta.json (après contrôles AVR/Legrand et confirmation explicite)
        #[arg(long)]
        allow_unverified: bool,
    },

    /// Applique en local un patch custom embarqué sur un fichier Intel HEX V01.19.02 sans borne connectée
    Patch {
        /// Fichier Intel HEX officiel V01.19.02 en entrée
        input_hex: PathBuf,

        /// Fichier Intel HEX patché en sortie
        output_hex: PathBuf,
    },

    /// Met à jour en local un fichier .hex officiel (V01.17.77 ou V01.18.10 -> V01.19.02) via bsdiff embarqué
    Update {
        /// Fichier Intel HEX officiel source (V01.17.77 ou V01.18.10) en entrée
        input_hex: PathBuf,

        /// Fichier Intel HEX officiel V01.19.02 reconstruit en sortie
        output_hex: PathBuf,
    },

    /// Ouvre le menu de diagnostic bootloader STK500v2 (CMD_SIGN_ON, LEAVE_PROGMODE, DTR/RTS...)
    DebugBootloader {
        /// Port série de la borne (ex: /dev/ttyUSB0, COM3). Auto-détecté si omis.
        #[arg(short, long)]
        port: Option<String>,
    },
}
