#![forbid(unsafe_code)]

pub mod auth;
pub mod avrdude;
pub mod bootloader_debug;
pub mod bsdiff_update;
pub mod cli;
pub mod commands;
pub mod firmware_trust;
pub mod i18n;
pub mod intel_hex;
pub mod patch;
pub mod serial_client;
pub mod whitelist;
pub mod wizard;

use anyhow::Result;
use clap::Parser;

use crate::cli::Cli;

#[tokio::main]
async fn main() -> Result<()> {
    let cli = Cli::parse();
    commands::run(cli).await
}
