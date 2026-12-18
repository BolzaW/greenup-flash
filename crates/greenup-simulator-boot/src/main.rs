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
    about = "ATmega2560 Bootloader simulator (UART1 STK500v2 + UART0 BLE OTA) for Green'up Premium charging stations"
)]
struct Cli {
    /// PTY symbolic link for UART1 (USB maintenance port used by greenup-flash / avrdude)
    #[arg(long, default_value = "/tmp/ttyUSB_sim_boot")]
    uart1: PathBuf,

    /// Optional PTY symbolic link for UART0 (BLE / OTA 260-byte port)
    #[arg(long)]
    uart0: Option<PathBuf>,

    /// Initial software version reported by the application firmware
    #[arg(long, default_value = "V01.19.02")]
    sw_version: String,

    /// Enables the custom firmware profile (About: + 5-digit UpdateAuth)
    #[arg(long)]
    custom_fw: bool,

    /// Optional application .hex file to preload into Flash (0x00000)
    #[arg(long)]
    app_hex: Option<PathBuf>,

    /// Optional bootloader .hex file to preload into Flash (0x3E000)
    #[arg(long)]
    bootloader_hex: Option<PathBuf>,

    /// Charging station serial number (6 characters)
    #[arg(long, default_value = "123456")]
    serial_number: String,

    /// Commercial reference (6 characters)
    #[arg(long, default_value = "058001")]
    reference: String,

    /// Hardware version
    #[arg(long, default_value = "V02.01.01")]
    hw_version: String,

    /// Production week/year (e.g. 12W23)
    #[arg(long, default_value = "12W23")]
    week_year: String,

    /// Uses accelerated delays (WDT 60 ms instead of 8.2 s)
    #[arg(long)]
    fast: bool,

    /// Starts directly in the bootloader window
    #[arg(long)]
    start_in_bootloader: bool,

    /// Prints RX/TX bytes and transitions live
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
    println!("  greenup-simulator-boot active");
    println!("  UART1 (USB/avrdude) : {}", worker.uart1_path().display());
    if let Some(u0) = worker.uart0_path() {
        println!("  UART0 (BLE/OTA)     : {}", u0.display());
    }
    println!("  Type 'help' for interactive commands.");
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
                    println!("Application state -> State:{ch}");
                } else {
                    println!("Usage: state <A|B|C|E|...>");
                }
            }
            "mains" => match parts.next() {
                Some("on") => {
                    worker.set_mains_present(true);
                    println!("230V mains (PC7) = PRESENT");
                }
                Some("off") => {
                    worker.set_mains_present(false);
                    println!("230V mains (PC7) = CUT");
                }
                _ => println!("Usage: mains <on|off>"),
            },
            "bootloader" => {
                worker.force_enter_bootloader();
                println!("Forced entry into the bootloader window.");
            }
            "fault" => match parts.next() {
                Some("auth") => {
                    worker.set_faults(|f| f.reject_update_auth = true);
                    println!("Fault enabled: UpdateAuth rejected");
                }
                Some("esc") => {
                    worker.set_faults(|f| f.ignore_esc_reboot = true);
                    println!("Fault enabled: ignore 0x1B");
                }
                Some("silent") => {
                    worker.set_faults(|f| f.bootloader_silent = true);
                    println!("Fault enabled: bootloader silent");
                }
                Some("corrupt") => {
                    worker.set_faults(|f| f.corrupt_flash_write = true);
                    println!("Fault enabled: Flash page 0 corruption");
                }
                Some("ota-timeout") => {
                    worker.set_faults(|f| f.force_ota_timeout = true);
                    println!("Fault enabled: UART0 OTA timeout");
                }
                Some("clear") => {
                    worker.set_faults(|f| *f = Default::default());
                    println!("All faults cleared.");
                }
                _ => println!("Usage: fault <auth|esc|silent|corrupt|ota-timeout|clear>"),
            },
            "help" => {
                println!(
                    "Commands: status | state <A..Z> | mains <on|off> | bootloader | fault <auth|esc|silent|corrupt|ota-timeout|clear> | quit"
                );
            }
            "quit" | "exit" => break,
            other => println!("Unknown command: '{other}' (type 'help')"),
        }
    }

    Ok(())
}
