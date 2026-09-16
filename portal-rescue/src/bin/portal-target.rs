#![forbid(unsafe_code)]

use std::{error::Error, path::PathBuf, str::FromStr};

use clap::{Args, Parser, Subcommand};
use portal_rescue::package::{build_agent, PackageAgentOptions};
use portal_rescue::target::{complete_journal, HandoffState, TargetMetadata, TargetPartitionPlan};

#[derive(Debug, Parser)]
#[command(name = "portal-target")]
struct Arguments {
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    WriteMetadata(MetadataArguments),
    PackageAgent(PackageAgentArguments),
    Complete(CompleteArguments),
    PlanPartitions(PartitionPlanArguments),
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

#[derive(Debug, Args)]
struct PackageAgentArguments {
    #[arg(long)]
    void_image: PathBuf,
    #[arg(long)]
    endpoint_binary: PathBuf,
    #[arg(long)]
    target_binary: PathBuf,
    #[arg(long)]
    composition: PathBuf,
    #[arg(long)]
    board_certificate: Option<PathBuf>,
    #[arg(long)]
    agent_announce: Option<String>,
    #[arg(long)]
    output_directory: PathBuf,
    #[arg(long)]
    work_directory: Option<PathBuf>,
    #[arg(long, default_value = "portal-agent")]
    package_name: String,
    #[arg(long, default_value = "0.1.0_1")]
    package_version: String,
}

#[derive(Debug, Args)]
struct CompleteArguments {
    #[arg(long)]
    handoff_journal: PathBuf,
}

#[derive(Debug, Args)]
struct PartitionPlanArguments {
    #[arg(long)]
    target_bytes: u64,
    #[arg(long)]
    output: PathBuf,
}

fn main() -> Result<(), Box<dyn Error + Send + Sync>> {
    let Arguments { command } = Arguments::parse();
    match command {
        Command::WriteMetadata(arguments) => write_metadata(arguments),
        Command::PackageAgent(arguments) => build_agent(PackageAgentOptions {
            void_image: arguments.void_image,
            endpoint_binary: arguments.endpoint_binary,
            target_binary: arguments.target_binary,
            composition: arguments.composition,
            board_certificate: arguments.board_certificate,
            agent_announce: arguments.agent_announce,
            output_directory: arguments.output_directory,
            work_directory: arguments.work_directory,
            package_name: arguments.package_name,
            package_version: arguments.package_version,
        }),
        Command::Complete(arguments) => {
            complete_journal(&arguments.handoff_journal)?;
            println!("portal_target_handoff=complete");
            Ok(())
        }
        Command::PlanPartitions(arguments) => {
            let plan = TargetPartitionPlan::for_target_bytes(arguments.target_bytes)?;
            plan.write(&arguments.output)?;
            println!(
                "portal_target_partition_plan={}",
                arguments.output.display()
            );
            Ok(())
        }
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
