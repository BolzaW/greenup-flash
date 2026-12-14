use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use clap::Parser;
use greenup_simulator_boot::app_uart::{BoardIdentity, FirmwareProfile};
use greenup_simulator_boot::lifecycle::{LifecycleTiming, SimBoard, SimBoardConfig};
use greenup_simulator_boot::memory::SimMemory;
use greenup_simulator_boot::pty::PtyPair;
use greenup_simulator_boot::worker::SimBoardWorker;

#[derive(Debug, Parser)]
#[command(
    name = "greenup-simulator-boot",
    about = "Simulateur ATmega2560 Bootloader (UART1 STK500v2 + UART0 BLE OTA) pour bornes Green'up Premium"
)]
struct Cli {
    /// Lien symbolique PTY pour UART1 (port USB maintenance utilise par greenup-flash / avrdude)
    #[arg(long, default_value = "/tmp/ttyUSB_sim_boot")]
    uart1: PathBuf,

    /// Lien symbolique PTY optionnel pour UART0 (port BLE / OTA 260 octets)
    #[arg(long)]
    uart0: Option<PathBuf>,

    /// Version logicielle initiale annoncee par le firmware applicatif
    #[arg(long, default_value = "V01.19.02")]
    sw_version: String,

    /// Active le profil firmware custom (About: + UpdateAuth 5 chiffres)
    #[arg(long)]
    custom_fw: bool,

    /// Fichier .hex applicatif optionnel a precharger en Flash (0x00000)
    #[arg(long)]
    app_hex: Option<PathBuf>,

    /// Fichier .hex bootloader optionnel a precharger en Flash (0x3E000)
    #[arg(long)]
    bootloader_hex: Option<PathBuf>,

    /// Numero de serie borne (6 caracteres)
    #[arg(long, default_value = "123456")]
    serial_number: String,

    /// Reference commerciale (6 caracteres)
    #[arg(long, default_value = "058001")]
    reference: String,

    /// Version materielle
    #[arg(long, default_value = "V02.01.01")]
    hw_version: String,

    /// Semaine/annee de production (ex: 12W23)
    #[arg(long, default_value = "12W23")]
    week_year: String,

    /// Utilise les delais acceleres (WDT 60 ms au lieu de 8,2 s)
    #[arg(long)]
    fast: bool,

    /// Demarre directement dans la fenetre bootloader
    #[arg(long)]
    start_in_bootloader: bool,

    /// Affiche les octets RX/TX et les transitions en direct
    #[arg(long, short)]
    verbose: bool,
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let cli = Cli::parse();

    let identity = BoardIdentity {
        hardware_version: cli.hw_version,
        serial_number: cli.serial_number,
        reference: cli.reference,
        week_year_production: cli.week_year,
        ..BoardIdentity::default()
    };

    let initial_firmware = FirmwareProfile {
        software_version: cli.sw_version.clone(),
        about: cli.custom_fw.then(|| {
            format!(
                "Custom FW patch {} (simulated) | Author: BolzaW",
                cli.sw_version
            )
        }),
        is_custom: cli.custom_fw,
    };

    let timing = if cli.fast {
        LifecycleTiming::fast_for_tests()
    } else {
        LifecycleTiming::realistic()
    };

    let mut board = SimBoard::new(SimBoardConfig {
        identity,
        initial_firmware: initial_firmware.clone(),
        timing,
        mains_present: true,
        start_in_bootloader: cli.start_in_bootloader,
    });

    if let Some(ref app_path) = cli.app_hex {
        board.memory.load_ihex_file(app_path)?;
    } else {
        let synthetic = SimMemory::build_synthetic_app_image(82_000, &cli.sw_version, 0xAA);
        board.load_app_image(&synthetic, initial_firmware)?;
    }

    if let Some(ref boot_path) = cli.bootloader_hex {
        board.memory.load_ihex_file(boot_path)?;
    }

    let pty1 = PtyPair::new(Some(&cli.uart1))?;
    let pty0 = match cli.uart0 {
        Some(ref path) => Some(PtyPair::new(Some(path))?),
        None => None,
    };

    let worker =
        SimBoardWorker::spawn_with_board(pty1, pty0, Arc::new(Mutex::new(board)), cli.verbose)?;

    println!("==============================================================");
    println!("  greenup-simulator-boot actif");
    println!("  UART1 (USB/avrdude) : {}", worker.uart1_path().display());
    if let Some(u0) = worker.uart0_path() {
        println!("  UART0 (BLE/OTA)     : {}", u0.display());
    }
    println!("  Tapez 'help' pour les commandes interactives.");
    println!("==============================================================");

    let mut input = String::new();
    let stdin = std::io::stdin();
    loop {
        input.clear();
        if stdin.read_line(&mut input)? == 0 {
            break;
        }
        let line = input.trim();
        if line.is_empty() {
            continue;
        }
        let mut parts = line.split_whitespace();
        match parts.next().unwrap_or("") {
            "status" => {
                let s = worker.snapshot();
                println!(
                    "Phase={:?} | FW={} (custom={}) | State={} | SN={} | Mains={} | LEDs(R={},W={},G={}) | AppSHA={}.. | BootSHA={}..",
                    s.phase,
                    s.firmware.software_version,
                    s.firmware.is_custom,
                    s.identity.initial_state,
                    s.identity.serial_number,
                    s.mains_present,
                    s.leds.red,
                    s.leds.white,
                    s.leds.green,
                    &s.app_sha256[..12],
                    &s.bootloader_sha256[..12],
                );
            }
            "state" => {
                if let Some(ch) = parts.next().and_then(|s| s.chars().next()) {
                    worker.set_app_state(ch);
                    println!("Etat applicatif -> State:{ch}");
                } else {
                    println!("Usage: state <A|B|C|E|...>");
                }
            }
            "mains" => match parts.next() {
                Some("on") => {
                    worker.set_mains_present(true);
                    println!("Secteur 230V (PC7) = PRESENT");
                }
                Some("off") => {
                    worker.set_mains_present(false);
                    println!("Secteur 230V (PC7) = COUPE");
                }
                _ => println!("Usage: mains <on|off>"),
            },
            "bootloader" => {
                worker.force_enter_bootloader();
                println!("Entree forcee en fenetre bootloader.");
            }
            "fault" => match parts.next() {
                Some("auth") => {
                    worker.set_faults(|f| f.reject_update_auth = true);
                    println!("Panne activee : rejet UpdateAuth");
                }
                Some("esc") => {
                    worker.set_faults(|f| f.ignore_esc_reboot = true);
                    println!("Panne activee : ignore 0x1B");
                }
                Some("silent") => {
                    worker.set_faults(|f| f.bootloader_silent = true);
                    println!("Panne activee : bootloader muet");
                }
                Some("corrupt") => {
                    worker.set_faults(|f| f.corrupt_flash_write = true);
                    println!("Panne activee : corruption Flash page 0");
                }
                Some("ota-timeout") => {
                    worker.set_faults(|f| f.force_ota_timeout = true);
                    println!("Panne activee : timeout OTA UART0");
                }
                Some("clear") => {
                    worker.set_faults(|f| *f = Default::default());
                    println!("Toutes les pannes effacees.");
                }
                _ => println!("Usage: fault <auth|esc|silent|corrupt|ota-timeout|clear>"),
            },
            "help" => {
                println!(
                    "Commandes : status | state <A..Z> | mains <on|off> | bootloader | fault <auth|esc|silent|corrupt|ota-timeout|clear> | quit"
                );
            }
            "quit" | "exit" => break,
            other => println!("Commande inconnue: '{other}' (tapez 'help')"),
        }
    }

    Ok(())
}
