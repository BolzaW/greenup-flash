use anyhow::{Result, bail};
use greenup_driver::{ATMEGA_BAUD_RATE, discover_candidate_ports};
use greenup_protocol::FRAME_TERMINATOR;

use crate::cli::{Cli, Commands};
use crate::patch::PatchManifest;

pub async fn run(cli: Cli) -> Result<()> {
    let manifests = PatchManifest::embedded_all()?;

    match cli.command {
        Commands::Info { port } => {
            let (candidate_primary, candidate_secondary) =
                discover_candidate_ports(port.as_deref(), None);
            println!(
                "[greenup-flash] Patchs embarqués : {} (protocole série {} bauds, terminateur {:?})",
                manifests.len(),
                ATMEGA_BAUD_RATE,
                FRAME_TERMINATOR
            );
            for m in &manifests {
                println!(
                    "  - MCU {} : V{} -> V{} ({} segments)",
                    m.mcu, m.source_version, m.target_version, m.segment_count
                );
            }
            println!(
                "[greenup-flash] Port demandé : {:?} | Ports candidats : ({}, {})",
                port, candidate_primary, candidate_secondary
            );
            bail!("La commande `info` (dialogue série borne) reste à implémenter.")
        }
        Commands::Backup {
            port,
            out,
            avrdude_path,
        } => {
            let _ = (&port, &out, &avrdude_path);
            bail!("La commande `backup` reste à implémenter.")
        }
        Commands::Flash {
            port,
            input_hex,
            avrdude_path,
        } => {
            let _ = (&port, &input_hex, &avrdude_path);
            bail!("La commande `flash` reste à implémenter.")
        }
        Commands::Restore {
            backup_hex,
            port,
            avrdude_path,
        } => {
            let _ = (&backup_hex, &port, &avrdude_path);
            bail!("La commande `restore` reste à implémenter.")
        }
        Commands::PatchOnly {
            input_hex,
            output_hex,
        } => {
            let _ = (&input_hex, &output_hex);
            bail!("La commande `patch-only` reste à implémenter.")
        }
    }
}
