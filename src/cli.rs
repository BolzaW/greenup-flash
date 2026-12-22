use std::path::PathBuf;

use clap::{Parser, Subcommand};

use crate::i18n::Lang;

/// Backup, in-memory patching and secure flashing for Legrand Green'up Premium chargers (ATmega2560).
///
/// When run without a subcommand in an interactive terminal, starts the guided multiple-choice wizard.
#[derive(Debug, Parser)]
#[command(
    name = "greenup-flash",
    version,
    about = "Backup, differential patching without proprietary binaries, and secure flashing for Green'up Premium chargers",
    propagate_version = true
)]
pub struct Cli {
    /// Language of the interactive interface (fr or en). Auto-detected if omitted.
    #[arg(long, value_enum, global = true)]
    pub lang: Option<Lang>,

    /// Enables the STK500v2 bootloader diagnostic menu in the interactive wizard
    #[arg(long, global = true)]
    pub debug: bool,

    #[command(subcommand)]
    pub command: Option<Commands>,
}

#[derive(Debug, Subcommand)]
pub enum Commands {
    /// Detects the charger, reads its versions/states and checks whether a compatible patch is embedded
    Info {
        /// Serial port of the charger (e.g. COM3, /dev/ttyACM0). Auto-detected if omitted.
        #[arg(short, long)]
        port: Option<String>,
    },

    /// Enters the bootloader and backs up the current Flash (and internal EEPROM) into ./backups/
    Backup {
        /// Serial port of the charger (e.g. COM3, /dev/ttyACM0). Auto-detected if omitted.
        #[arg(short, long)]
        port: Option<String>,

        /// Explicit output path for the saved .hex file
        #[arg(short, long)]
        out: Option<PathBuf>,

        /// Explicit path to the avrdude executable
        #[arg(long)]
        avrdude_path: Option<PathBuf>,

        /// Skip backing up the 4 KB internal EEPROM alongside the Flash dump
        #[arg(long)]
        no_eeprom: bool,
    },

    /// Full pipeline: info -> bootloader -> read -> update if needed -> patch -> info -> bootloader -> flash
    InstallCustom {
        /// Serial port of the charger (e.g. COM3, /dev/ttyACM0). Auto-detected if omitted.
        #[arg(short, long)]
        port: Option<String>,

        /// Explicit path to the avrdude executable
        #[arg(long)]
        avrdude_path: Option<PathBuf>,
    },

    /// Flashes an authorized Intel HEX firmware (whitelist or verified .meta.json backup) onto the charger
    Flash {
        /// Path of the .hex file authorized for flashing
        firmware_hex: PathBuf,

        /// Serial port of the charger (e.g. COM3, /dev/ttyACM0). Auto-detected if omitted.
        #[arg(short, long)]
        port: Option<String>,

        /// Explicit path to the avrdude executable
        #[arg(long)]
        avrdude_path: Option<PathBuf>,

        /// [EXPERT CLI] Allows flashing a binary outside the whitelist/without .meta.json (after AVR/Legrand checks and explicit confirmation)
        #[arg(long)]
        allow_unverified: bool,
    },

    /// Catches the STK500v2 bootloader at cold boot (circuit breaker OFF->ON) and flashes without UpdateAuth
    Rescue {
        /// Path of the .hex file authorized for flashing (official or .meta.json backup)
        firmware_hex: PathBuf,

        /// Serial port of the charger (e.g. COM3, /dev/ttyUSB0). Auto-detected if omitted.
        #[arg(short, long)]
        port: Option<String>,

        /// Maximum time to wait for the bootloader at startup, in seconds (default: 120)
        #[arg(long, default_value_t = 120)]
        timeout: u64,

        /// Explicit path to the avrdude executable
        #[arg(long)]
        avrdude_path: Option<PathBuf>,

        /// [EXPERT CLI] Allows flashing a binary outside the whitelist/without .meta.json (after AVR/Legrand checks and explicit confirmation)
        #[arg(long)]
        allow_unverified: bool,
    },

    /// Applies an embedded custom patch locally to a V01.19.02 Intel HEX file, with no charger connected
    Patch {
        /// Input official V01.19.02 Intel HEX file
        input_hex: PathBuf,

        /// Output patched Intel HEX file
        output_hex: PathBuf,
    },

    /// Locally updates an official .hex file (V01.17.77 or V01.18.10 -> V01.19.02) using the embedded bsdiff
    Update {
        /// Input official source Intel HEX file (V01.17.77 or V01.18.10)
        input_hex: PathBuf,

        /// Output rebuilt official V01.19.02 Intel HEX file
        output_hex: PathBuf,
    },

    /// Restores a 4 KB internal EEPROM backup (.eeprom.hex, .eep or .bin) via STK500v2 (diff-only + verification)
    RestoreEeprom {
        /// Path of the 4 KB EEPROM image to restore (.eeprom.hex, .eep or .bin)
        eeprom_file: PathBuf,

        /// Serial port of the charger (e.g. COM3, /dev/ttyUSB0). Auto-detected if omitted.
        #[arg(short, long)]
        port: Option<String>,

        /// Catch the bootloader at cold boot (circuit breaker OFF->ON) without UpdateAuth
        #[arg(long)]
        rescue: bool,

        /// Maximum time to wait for the bootloader in --rescue mode, in seconds (default: 120)
        #[arg(long, default_value_t = 120)]
        timeout: u64,

        /// [EXPERT CLI] Allows restoring an EEPROM image whose hardware identity differs from the connected board
        #[arg(long)]
        allow_mismatch: bool,
    },

    /// Checks GitHub Releases and updates the greenup-flash binary in place (SHA-256 verified)
    SelfUpdate {
        /// Check whether a newer version is available without downloading or replacing the binary
        #[arg(long)]
        check: bool,

        /// Force downloading and reinstalling the latest release even if already up to date
        #[arg(long)]
        force: bool,
    },

    /// Opens the STK500v2 bootloader diagnostic menu (CMD_SIGN_ON, LEAVE_PROGMODE, DTR/RTS...)
    DebugBootloader {
        /// Serial port of the charger (e.g. /dev/ttyUSB0, COM3). Auto-detected if omitted.
        #[arg(short, long)]
        port: Option<String>,
    },
}
