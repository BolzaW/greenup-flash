#![forbid(unsafe_code)]

use anyhow::Result;
use clap::Parser;
use greenup_flash::cli::Cli;
use greenup_flash::commands;

#[tokio::main]
async fn main() -> Result<()> {
    let cli = Cli::parse();
    commands::run(cli).await
}
