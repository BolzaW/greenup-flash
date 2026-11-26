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

    /// Pipeline complet : pré-checks -> backup -> patch vérifié SHA-256 -> flash -> vérification post-reboot
    Flash {
        /// Port série de la borne (ex: COM3, /dev/ttyACM0). Auto-détecté si omis.
        #[arg(short, long)]
        port: Option<String>,

        /// Fichier Intel HEX d'origine existant à utiliser comme source (utile si la borne est déjà patchée)
        #[arg(long)]
        input_hex: Option<PathBuf>,

        /// Chemin explicite vers l'exécutable avrdude
        #[arg(long)]
        avrdude_path: Option<PathBuf>,
    },

    /// Restaure un fichier firmware Intel HEX sauvegardé vers la borne
    Restore {
        /// Chemin du fichier .hex de sauvegarde à restaurer
        backup_hex: PathBuf,

        /// Port série de la borne (ex: COM3, /dev/ttyACM0). Auto-détecté si omis.
        #[arg(short, long)]
        port: Option<String>,

        /// Chemin explicite vers l'exécutable avrdude
        #[arg(long)]
        avrdude_path: Option<PathBuf>,
    },

    /// Applique hors-ligne un patch embarqué sur un fichier Intel HEX d'origine sans borne connectée
    PatchOnly {
        /// Fichier Intel HEX officiel en entrée
        input_hex: PathBuf,

        /// Fichier Intel HEX patché en sortie
        output_hex: PathBuf,
    },

    /// Ouvre le menu de diagnostic bootloader STK500v2 (CMD_SIGN_ON, LEAVE_PROGMODE, DTR/RTS...)
    DebugBootloader {
        /// Port série de la borne (ex: /dev/ttyUSB0, COM3). Auto-détecté si omis.
        #[arg(short, long)]
        port: Option<String>,
    },
}
