use std::io::IsTerminal;
use std::path::{Path, PathBuf};

use std::time::Duration;

use anyhow::{Context, Result};
use clap::CommandFactory;
use dialoguer::console::{Term, style};
use dialoguer::theme::ColorfulTheme;
use dialoguer::{Input, Select};

use crate::avrdude::{AvrdudeStatus, MIN_AVRDUDE_VERSION, check_status};
use crate::bootloader_debug;
use crate::bsdiff_update::OFFICIAL_UPDATE_PATCHES;
use crate::cli::Cli;
use crate::commands::{
    DEFAULT_BACKUPS_DIR, run_backup, run_flash, run_info, run_install_custom, run_patch,
    run_rescue, run_restore_eeprom, run_update,
};
use crate::i18n::{Lang, Messages};
use crate::patch::PatchManifest;
use crate::serial_client::list_serial_ports;
use crate::update_check::{UpdateCheckStatus, check_for_update};

/// Starts the interactive multiple-choice wizard (Clonezilla style) in FR or EN.
pub fn run(manifests: &[PatchManifest], initial_lang: Lang, debug_mode: bool) -> Result<()> {
    if !std::io::stdin().is_terminal() {
        let mut cmd = Cli::command();
        cmd.print_help()?;
        println!();
        return Ok(());
    }

    let theme = make_theme();
    let mut lang = initial_lang;
    let mut msg = Messages::load(lang);
    let update_status = check_for_update();

    let _ = Term::stdout().clear_screen();
    print_banner(manifests, &msg, &update_status);

    loop {
        println!();
        let mut choices: Vec<&str> = vec![
            msg.menu_install_custom.as_str(),
            msg.menu_info.as_str(),
            msg.menu_backup.as_str(),
            msg.menu_flash.as_str(),
            msg.menu_patch.as_str(),
            msg.menu_update.as_str(),
            msg.menu_rescue.as_str(),
            msg.menu_restore_eeprom.as_str(),
            msg.menu_language.as_str(),
        ];
        let language_idx = 8;
        let debug_idx = if debug_mode {
            let idx = choices.len();
            choices.push(msg.menu_debug.as_str());
            Some(idx)
        } else {
            None
        };
        choices.push(msg.menu_quit.as_str());

        println!("{}", style(&msg.main_prompt).bold());
        println!();
        let selection = Select::with_theme(&theme)
            .items(&choices)
            .default(0)
            .interact()
            .context(msg.selection_cancelled.clone())?;

        // Hot language switch with screen clearing
        if selection == language_idx {
            if let Some(new_lang) = prompt_language(&theme, lang, &msg)? {
                lang = new_lang;
                crate::i18n::set_lang(lang);
                msg = Messages::load(lang);
                let _ = Term::stdout().clear_screen();
                print_banner(manifests, &msg, &update_status);
            }
            continue;
        }

        if Some(selection) == debug_idx {
            println!();
            if let Some(port) = prompt_serial_port(&theme, &msg)? {
                let _ = bootloader_debug::run_debug_menu(&port);
            }
            let _ = Term::stdout().clear_screen();
            print_banner(manifests, &msg, &update_status);
            continue;
        }

        println!();
        let outcome: Result<()> = match selection {
            0 => wizard_install_custom(&theme, manifests, lang, &msg),
            1 => wizard_info(&theme, manifests, &msg),
            2 => wizard_backup(&theme, &msg),
            3 => wizard_flash(&theme, &msg),
            4 => wizard_patch(&theme, manifests, &msg),
            5 => wizard_update(&theme, &msg),
            6 => wizard_rescue(&theme, &msg),
            7 => wizard_restore_eeprom(&theme, &msg),
            _ => {
                println!("{}", msg.goodbye);
                return Ok(());
            }
        };

        if let Err(err) = outcome {
            eprintln!("\n{} : {err:#}", msg.error_prefix);
        }

        println!();
        let _: String = Input::with_theme(&theme)
            .with_prompt(&msg.press_enter)
            .allow_empty(true)
            .interact_text()
            .unwrap_or_default();
    }
}

fn make_theme() -> ColorfulTheme {
    ColorfulTheme {
        prompt_prefix: style(String::new()),
        prompt_suffix: style(String::new()),
        success_prefix: style(String::new()),
        success_suffix: style(String::new()),
        error_prefix: style(String::new()),
        active_item_prefix: style("❯ ".to_string()).for_stderr().green(),
        inactive_item_prefix: style("  ".to_string()).for_stderr(),
        ..ColorfulTheme::default()
    }
}

fn print_banner(manifests: &[PatchManifest], msg: &Messages, update_status: &UpdateCheckStatus) {
    let bolt_lines = [
        "     ▄▄█▀     ",
        "   ▄██▀       ",
        "  ███████▄    ",
        "     ▄██▀     ",
        "   ▄█▀        ",
    ];
    let right_lines = [
        style(format!("greenup-flash v{}", env!("CARGO_PKG_VERSION")))
            .bold()
            .to_string(),
        msg.banner_wizard_label.clone(),
        "─────────────────────────────────────────".to_string(),
        msg.banner_subtitle.clone(),
        String::new(),
    ];

    println!("==============================================================");
    for (bolt, right) in bolt_lines.iter().zip(right_lines.iter()) {
        if right.is_empty() {
            println!("  {}", style(bolt).cyan());
        } else {
            println!("  {}  {}", style(bolt).cyan(), right);
        }
    }
    println!("==============================================================");
    println!("  {}", msg.banner_embedded_patches);
    for m in manifests {
        let mcu_display = if m.mcu.eq_ignore_ascii_case("atmega2560") {
            "ATmega2560"
        } else {
            m.mcu.as_str()
        };
        let line = msg
            .banner_patch_line
            .replace("{mcu}", mcu_display)
            .replace("{src}", &m.source_version)
            .replace("{tgt}", &m.target_version)
            .replace("{count}", &m.segment_count.to_string());
        println!("    {line}");
    }
    println!("  {}", msg.banner_embedded_updates);
    for u in OFFICIAL_UPDATE_PATCHES {
        let line = msg
            .banner_update_line
            .replace("{mcu}", u.mcu)
            .replace("{src}", u.source_version)
            .replace("{tgt}", u.target_version);
        println!("    {line}");
    }
    println!();
    println!("  {}", style(&msg.banner_safety_1).yellow().bold());
    println!("  {}", style(&msg.banner_safety_2).yellow().bold());
    println!();

    let min_ver = format!("{}.{}", MIN_AVRDUDE_VERSION.0, MIN_AVRDUDE_VERSION.1);
    match check_status(None) {
        AvrdudeStatus::Ready { version_raw, .. } => {
            let line = msg.banner_avrdude_ok.replace("{version}", &version_raw);
            println!("  \x1b[32m{line}\x1b[0m");
        }
        AvrdudeStatus::TooOld { version_raw, .. } => {
            let line = msg
                .banner_avrdude_too_old
                .replace("{version}", &version_raw)
                .replace("{min}", &min_ver);
            println!("  \x1b[31m{line}\x1b[0m");
        }
        AvrdudeStatus::Missing { reason } => {
            let line = msg.banner_avrdude_missing.replace("{reason}", &reason);
            println!("  \x1b[31m{line}\x1b[0m");
        }
        AvrdudeStatus::UnknownVersion { .. } => {
            println!("  \x1b[33m{}\x1b[0m", msg.banner_avrdude_unknown);
        }
    }

    if let UpdateCheckStatus::UpdateAvailable { latest, url } = update_status {
        let line = msg
            .banner_update_available
            .replace("{latest}", latest)
            .replace("{current}", env!("CARGO_PKG_VERSION"))
            .replace("{url}", url);
        println!("  \x1b[33m{line}\x1b[0m");
    }

    println!("==============================================================");
}

fn prompt_language(theme: &ColorfulTheme, current: Lang, msg: &Messages) -> Result<Option<Lang>> {
    let items = ["Français (fr)", "English (en)", msg.back_to_menu.as_str()];
    let default_idx = match current {
        Lang::Fr => 1,
        Lang::En => 0,
    };

    println!();
    println!("{}", style(&msg.language_prompt).bold());
    println!();
    let idx = Select::with_theme(theme)
        .items(&items)
        .default(default_idx)
        .interact()?;

    match idx {
        0 => Ok(Some(Lang::Fr)),
        1 => Ok(Some(Lang::En)),
        _ => Ok(None),
    }
}

fn prompt_yes_no(
    theme: &ColorfulTheme,
    prompt: &str,
    msg: &Messages,
    default_yes: bool,
) -> Result<bool> {
    let items = if default_yes {
        [msg.yes_label.as_str(), msg.no_label.as_str()]
    } else {
        [msg.no_label.as_str(), msg.yes_label.as_str()]
    };

    println!();
    println!("{}", style(prompt).bold());
    println!();
    let idx = Select::with_theme(theme)
        .items(&items)
        .default(0)
        .interact()?;

    Ok(if default_yes { idx == 0 } else { idx == 1 })
}

fn wizard_info(theme: &ColorfulTheme, manifests: &[PatchManifest], msg: &Messages) -> Result<()> {
    let Some(port) = prompt_serial_port(theme, msg)? else {
        return Ok(());
    };
    run_info(Some(&port), manifests)
}

fn wizard_backup(theme: &ColorfulTheme, msg: &Messages) -> Result<()> {
    let Some(port) = prompt_serial_port(theme, msg)? else {
        return Ok(());
    };
    let prompt = msg
        .backup_confirm
        .replace("{port}", &port)
        .replace("{dir}", DEFAULT_BACKUPS_DIR);
    if !prompt_yes_no(theme, &prompt, msg, true)? {
        println!("{}", msg.cancelled);
        return Ok(());
    }
    let _ = run_backup(Some(&port), None, None)?;
    Ok(())
}

fn wizard_install_custom(
    theme: &ColorfulTheme,
    manifests: &[PatchManifest],
    lang: Lang,
    msg: &Messages,
) -> Result<()> {
    let Some(port) = prompt_serial_port(theme, msg)? else {
        return Ok(());
    };

    println!("\n{}", msg.install_custom_summary_title);
    println!(
        "{}",
        msg.install_custom_summary_port.replace("{port}", &port)
    );
    println!("{}", msg.install_custom_summary_pipeline);
    println!("{}", msg.install_custom_summary_checks);
    println!();

    run_install_custom(Some(&port), None, manifests, lang)
}

fn wizard_flash(theme: &ColorfulTheme, msg: &Messages) -> Result<()> {
    let Some(firmware_hex) = prompt_hex_file(theme, &msg.flash_select_hex, msg)? else {
        return Ok(());
    };
    let Some(port) = prompt_serial_port(theme, msg)? else {
        return Ok(());
    };

    println!("\n{}", msg.flash_summary_title);
    println!(
        "{}",
        msg.flash_summary_file
            .replace("{path}", &firmware_hex.display().to_string())
    );
    println!("{}", msg.flash_summary_port.replace("{port}", &port));

    if !prompt_yes_no(theme, &msg.flash_confirm, msg, false)? {
        println!("{}", msg.flash_cancelled);
        return Ok(());
    }

    run_flash(&firmware_hex, Some(&port), None, false)
}

fn wizard_rescue(theme: &ColorfulTheme, msg: &Messages) -> Result<()> {
    let Some(firmware_hex) = prompt_hex_file(theme, &msg.flash_select_hex, msg)? else {
        return Ok(());
    };
    let Some(port) = prompt_serial_port(theme, msg)? else {
        return Ok(());
    };

    println!();
    println!("{}", style(&msg.rescue_summary_title).bold());
    println!(
        "{}",
        msg.flash_summary_file
            .replace("{path}", &firmware_hex.display().to_string())
    );
    println!("{}", msg.flash_summary_port.replace("{port}", &port));
    println!("{}", msg.rescue_summary_note);
    println!();

    if !prompt_yes_no(theme, &msg.rescue_confirm, msg, false)? {
        println!("{}", msg.rescue_cancelled);
        return Ok(());
    }

    run_rescue(
        &firmware_hex,
        Some(&port),
        Duration::from_secs(120),
        None,
        false,
    )
}

fn wizard_restore_eeprom(theme: &ColorfulTheme, msg: &Messages) -> Result<()> {
    let Some(eeprom_file) = prompt_eeprom_file(theme, &msg.eeprom_select_file, msg)? else {
        return Ok(());
    };

    let mode_items = [
        msg.eeprom_mode_normal.as_str(),
        msg.eeprom_mode_rescue.as_str(),
        msg.back_to_menu.as_str(),
    ];
    println!("{}", style(&msg.eeprom_mode_prompt).bold());
    println!();
    let mode_idx = Select::with_theme(theme)
        .items(&mode_items)
        .default(0)
        .interact()?;
    let rescue = match mode_idx {
        0 => false,
        1 => true,
        _ => return Ok(()),
    };

    let Some(port) = prompt_serial_port(theme, msg)? else {
        return Ok(());
    };

    let mode_label = if rescue {
        msg.eeprom_mode_rescue.as_str()
    } else {
        msg.eeprom_mode_normal.as_str()
    };

    println!();
    println!("{}", style(&msg.eeprom_restore_summary_title).bold());
    println!(
        "{}",
        msg.eeprom_restore_summary_file
            .replace("{path}", &eeprom_file.display().to_string())
    );
    println!("{}", msg.flash_summary_port.replace("{port}", &port));
    println!(
        "{}",
        msg.eeprom_restore_summary_mode
            .replace("{mode}", mode_label)
    );
    println!();

    if !prompt_yes_no(theme, &msg.eeprom_restore_confirm, msg, false)? {
        println!("{}", msg.restore_eeprom_cancelled);
        return Ok(());
    }

    run_restore_eeprom(
        &eeprom_file,
        Some(&port),
        rescue,
        Duration::from_secs(120),
        false,
    )
}

fn wizard_patch(theme: &ColorfulTheme, manifests: &[PatchManifest], msg: &Messages) -> Result<()> {
    let Some(input_hex) = prompt_hex_file(theme, &msg.patch_select_hex, msg)? else {
        return Ok(());
    };

    let default_out = input_hex
        .file_stem()
        .map(|s| format!("{}_patched.hex", s.to_string_lossy()))
        .unwrap_or_else(|| "patched_v00_11_91.hex".to_string());

    let out_str: String = Input::with_theme(theme)
        .with_prompt(&msg.patch_output_prompt)
        .default(default_out)
        .interact_text()?;

    run_patch(&input_hex, Path::new(out_str.trim()), manifests)
}

fn wizard_update(theme: &ColorfulTheme, msg: &Messages) -> Result<()> {
    let Some(input_hex) = prompt_hex_file(theme, &msg.update_select_hex, msg)? else {
        return Ok(());
    };

    let default_out = input_hex
        .file_stem()
        .map(|s| format!("{}_v01_19_02.hex", s.to_string_lossy()))
        .unwrap_or_else(|| "FirmwareBoardA-V01_19_02.hex".to_string());

    let out_str: String = Input::with_theme(theme)
        .with_prompt(&msg.update_output_prompt)
        .default(default_out)
        .interact_text()?;

    run_update(&input_hex, Path::new(out_str.trim()))
}

fn prompt_serial_port(theme: &ColorfulTheme, msg: &Messages) -> Result<Option<String>> {
    loop {
        let ports = list_serial_ports();
        let mut items: Vec<String> = ports
            .iter()
            .map(|p| format!("{} — {}", p.name, p.description))
            .collect();
        let refresh_idx = items.len();
        items.push(msg.port_refresh.clone());
        let manual_idx = items.len();
        items.push(msg.port_manual.clone());
        let cancel_idx = items.len();
        items.push(msg.back_to_menu.clone());

        let prompt = if ports.is_empty() {
            &msg.port_prompt_none
        } else {
            &msg.port_prompt
        };

        println!("{}", style(prompt).bold());
        println!();
        let idx = Select::with_theme(theme)
            .items(&items)
            .default(0)
            .interact()?;

        if idx < ports.len() {
            return Ok(Some(ports[idx].name.clone()));
        } else if idx == refresh_idx {
            println!();
            continue;
        } else if idx == manual_idx {
            let port: String = Input::with_theme(theme)
                .with_prompt(&msg.port_manual_prompt)
                .interact_text()?;
            let trimmed = port.trim().to_string();
            if !trimmed.is_empty() {
                return Ok(Some(trimmed));
            }
        } else if idx == cancel_idx {
            return Ok(None);
        }
    }
}

fn prompt_hex_file(theme: &ColorfulTheme, prompt: &str, msg: &Messages) -> Result<Option<PathBuf>> {
    let mut files = discover_hex_files();
    files.sort();
    files.reverse();

    let mut items: Vec<String> = files.iter().map(|p| p.display().to_string()).collect();
    let manual_idx = items.len();
    items.push(msg.hex_manual.clone());
    items.push(msg.back_to_menu.clone());

    println!("{}", style(prompt).bold());
    println!();
    let idx = Select::with_theme(theme)
        .items(&items)
        .default(0)
        .interact()?;

    if idx < files.len() {
        Ok(Some(files[idx].clone()))
    } else if idx == manual_idx {
        let path_str: String = Input::with_theme(theme)
            .with_prompt(&msg.hex_manual_prompt)
            .interact_text()?;
        let trimmed = path_str.trim();
        if trimmed.is_empty() {
            Ok(None)
        } else {
            Ok(Some(PathBuf::from(trimmed)))
        }
    } else {
        Ok(None)
    }
}

fn prompt_eeprom_file(
    theme: &ColorfulTheme,
    prompt: &str,
    msg: &Messages,
) -> Result<Option<PathBuf>> {
    let mut files = discover_eeprom_files();
    files.sort_by(|a, b| {
        let a_ee = a.to_string_lossy().to_ascii_lowercase().contains("eeprom");
        let b_ee = b.to_string_lossy().to_ascii_lowercase().contains("eeprom");
        b_ee.cmp(&a_ee).then_with(|| b.cmp(a))
    });

    let mut items: Vec<String> = files.iter().map(|p| p.display().to_string()).collect();
    let manual_idx = items.len();
    items.push(msg.eeprom_manual.clone());
    items.push(msg.back_to_menu.clone());

    println!("{}", style(prompt).bold());
    println!();
    let idx = Select::with_theme(theme)
        .items(&items)
        .default(0)
        .interact()?;

    if idx < files.len() {
        Ok(Some(files[idx].clone()))
    } else if idx == manual_idx {
        let path_str: String = Input::with_theme(theme)
            .with_prompt(&msg.eeprom_manual_prompt)
            .interact_text()?;
        let trimmed = path_str.trim();
        if trimmed.is_empty() {
            Ok(None)
        } else {
            Ok(Some(PathBuf::from(trimmed)))
        }
    } else {
        Ok(None)
    }
}

/// Discovers candidate EEPROM files (`.eeprom.hex`, `.eep`, `.bin`) in `.` and `./backups/`.
fn discover_eeprom_files() -> Vec<PathBuf> {
    let mut results = Vec::new();
    let mut seen = std::collections::HashSet::new();

    for dir in [Path::new("."), Path::new(DEFAULT_BACKUPS_DIR)] {
        let Ok(entries) = std::fs::read_dir(dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_file() {
                continue;
            }
            let name_lower = path
                .file_name()
                .map(|n| n.to_string_lossy().to_ascii_lowercase())
                .unwrap_or_default();
            let ext_lower = path
                .extension()
                .and_then(|e| e.to_str())
                .map(|e| e.to_ascii_lowercase())
                .unwrap_or_default();
            if name_lower.ends_with(".eeprom.hex") || ext_lower == "eep" || ext_lower == "bin" {
                let clean = path
                    .strip_prefix(".")
                    .map(|p| p.to_path_buf())
                    .unwrap_or(path);
                if seen.insert(clean.clone()) {
                    results.push(clean);
                }
            }
        }
    }

    results
}

/// Discovers firmware `.hex` files in the current directory (`.`) and in `./backups/`,
/// excluding `*.eeprom.hex` dumps so they cannot be selected by mistake for firmware flashing.
fn discover_hex_files() -> Vec<PathBuf> {
    let mut results = Vec::new();
    let mut seen = std::collections::HashSet::new();

    // 1. Current directory
    collect_hex_in_dir(Path::new("."), &mut results, &mut seen);

    // 2. backups/ directory
    collect_hex_in_dir(Path::new(DEFAULT_BACKUPS_DIR), &mut results, &mut seen);

    results
}

fn collect_hex_in_dir(
    dir: &Path,
    results: &mut Vec<PathBuf>,
    seen: &mut std::collections::HashSet<PathBuf>,
) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let name_lower = path
            .file_name()
            .map(|n| n.to_string_lossy().to_ascii_lowercase())
            .unwrap_or_default();
        if path.is_file()
            && !name_lower.ends_with(".eeprom.hex")
            && path
                .extension()
                .and_then(|ext| ext.to_str())
                .is_some_and(|ext| ext.eq_ignore_ascii_case("hex"))
        {
            let clean_path = if let Ok(stripped) = path.strip_prefix(".") {
                stripped.to_path_buf()
            } else {
                path
            };
            if seen.insert(clean_path.clone()) {
                results.push(clean_path);
            }
        }
    }
}
