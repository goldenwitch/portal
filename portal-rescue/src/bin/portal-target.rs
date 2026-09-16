#![forbid(unsafe_code)]

use std::{error::Error, path::PathBuf, str::FromStr};

use clap::{Parser, Subcommand};
use portal_rescue::target::{HandoffState, TargetMetadata};

#[derive(Debug, Parser)]
#[command(name = "portal-target")]
struct Arguments {
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    WriteMetadata(MetadataArguments),
}

#[derive(Debug, Parser)]
struct MetadataArguments {
    #[arg(long)]
    layout_manifest: PathBuf,
    #[arg(long)]
    handoff_journal: PathBuf,
    #[arg(long)]
    target_image: PathBuf,
    #[arg(long)]
    void_image: PathBuf,
    #[arg(long)]
    void_image_bytes: u64,
    #[arg(long)]
    void_image_sha256: String,
    #[arg(long, default_value = "prepared")]
    state: String,
    #[arg(long)]
    portal_package: Option<String>,
    #[arg(long)]
    portal_package_sha256: Option<String>,
    #[arg(long)]
    void_root: Option<String>,
}

fn main() -> Result<(), Box<dyn Error + Send + Sync>> {
    let Arguments { command } = Arguments::parse();
    match command {
        Command::WriteMetadata(arguments) => write_metadata(arguments),
    }
}

fn write_metadata(arguments: MetadataArguments) -> Result<(), Box<dyn Error + Send + Sync>> {
    let state = HandoffState::from_str(&arguments.state)?;
    TargetMetadata {
        target_image: arguments.target_image,
        void_image: arguments.void_image,
        void_image_bytes: arguments.void_image_bytes,
        void_image_sha256: arguments.void_image_sha256,
        handoff_state: state,
        portal_package: arguments.portal_package,
        portal_package_sha256: arguments.portal_package_sha256,
        void_root: arguments.void_root,
    }
    .write(&arguments.layout_manifest, &arguments.handoff_journal)?;
    println!("portal_target_metadata=written state={state}");
    Ok(())
}
