#![forbid(unsafe_code)]

use std::{error::Error, path::PathBuf};

use clap::{ArgAction, Args, Parser, Subcommand};

use portal_compose::{
    mint, verify_composition, BoardManifest, BoardPolicyManifest, BoardServerManifest,
    ChannelManifest, ContractManifest, ExecutionEntryPoint, MintOptions, ProtocolManifest,
    RedundancyManifest, RedundancyStrategy,
};

#[derive(Debug, Parser)]
#[command(name = "portal-compose")]
struct Cli {
    #[command(subcommand)]
    command: CliCommand,
}

#[derive(Debug, Subcommand)]
enum CliCommand {
    #[command(alias = "compose")]
    Mint(Box<MintCommand>),
    Verify(CompositionCommand),
    Select(SelectCommand),
}

#[derive(Debug, Args)]
struct MintCommand {
    #[arg(long, value_name = "DIR")]
    output: PathBuf,
    #[arg(long)]
    composition_id: Option<String>,
    #[arg(long)]
    portal_entropy: Option<String>,
    #[arg(long, default_value = "portal.rescue")]
    protocol_id: String,
    #[arg(long, default_value = "1")]
    protocol_version: String,
    #[arg(long, default_value = "grpc")]
    encoding: String,
    #[arg(
        long = "board-server",
        value_names = ["ID", "ADDRESS", "SERVER_NAME"],
        num_args = 3,
        action = ArgAction::Append
    )]
    board_servers: Vec<String>,
    #[arg(long, default_value = "portal-target")]
    channel_id: String,
    #[arg(long, default_value = "portal.wake.v1")]
    channel_domain: String,
    #[arg(long, default_value_t = 3)]
    confirmations: usize,
    #[arg(long, default_value = "full-packet-replication-v1")]
    redundancy_strategy: String,
    #[arg(long, default_value_t = portal::BOARD_ENDPOINT_COUNT)]
    redundancy_replicas: usize,
    #[arg(long, default_value_t = 3)]
    redundancy_quorum: usize,
    #[arg(
        long = "entrypoint",
        value_names = ["NAME", "KIND", "TARGET"],
        num_args = 3,
        action = ArgAction::Append
    )]
    entrypoints: Vec<String>,
}

#[derive(Debug, Args)]
struct CompositionCommand {
    #[arg(long, value_name = "DIR")]
    composition: PathBuf,
}

#[derive(Debug, Args)]
struct SelectCommand {
    #[arg(long, value_name = "DIR")]
    composition: PathBuf,
    #[arg(long)]
    entrypoint: String,
}

fn main() -> Result<(), Box<dyn Error>> {
    match Cli::parse().command {
        CliCommand::Mint(arguments) => mint_command(mint_arguments(*arguments)?),
        CliCommand::Verify(arguments) => verify_command(arguments.composition),
        CliCommand::Select(arguments) => select_command(SelectArguments {
            composition: arguments.composition,
            entrypoint: arguments.entrypoint,
        }),
    }
}

struct MintArguments {
    output: PathBuf,
    composition_id: Option<String>,
    portal_entropy_hex: Option<String>,
    contract: ContractManifest,
    protocol: ProtocolManifest,
    board_servers: Vec<BoardServerManifest>,
    policy: Option<BoardPolicyManifest>,
    channel: Option<ChannelManifest>,
    entrypoints: Vec<ExecutionEntryPoint>,
}

struct SelectArguments {
    composition: PathBuf,
    entrypoint: String,
}

fn mint_arguments(arguments: MintCommand) -> Result<MintArguments, Box<dyn Error>> {
    let board_servers = triplets(arguments.board_servers, "--board-server")?
        .into_iter()
        .map(|values| BoardServerManifest {
            id: values[0].clone(),
            address: values[1].clone(),
            server_name: values[2].clone(),
        })
        .collect();
    let entrypoints = triplets(arguments.entrypoints, "--entrypoint")?
        .into_iter()
        .map(|values| ExecutionEntryPoint {
            name: values[0].clone(),
            kind: values[1].clone(),
            target: values[2].clone(),
        })
        .collect();
    if arguments.redundancy_strategy != "full-packet-replication-v1" {
        return Err(format!(
            "unsupported redundancy strategy: {}",
            arguments.redundancy_strategy
        )
        .into());
    }
    Ok(MintArguments {
        output: arguments.output,
        composition_id: arguments.composition_id,
        portal_entropy_hex: arguments.portal_entropy,
        contract: ContractManifest::remote_shell(),
        protocol: ProtocolManifest {
            identifier: arguments.protocol_id,
            version: arguments.protocol_version,
            encoding: arguments.encoding,
        },
        board_servers,
        channel: Some(ChannelManifest {
            id: arguments.channel_id,
            domain: arguments.channel_domain,
        }),
        policy: Some(BoardPolicyManifest {
            confirmations: arguments.confirmations,
            redundancy: RedundancyManifest {
                strategy: RedundancyStrategy::FullPacketReplicationV1,
                replicas: arguments.redundancy_replicas,
                quorum: arguments.redundancy_quorum,
            },
        }),
        entrypoints,
    })
}

fn triplets(values: Vec<String>, option: &str) -> Result<Vec<[String; 3]>, Box<dyn Error>> {
    let (triplets, remainder) = values.as_chunks::<3>();
    if !remainder.is_empty() {
        return Err(format!("{option} requires three values per occurrence").into());
    }
    Ok(triplets
        .iter()
        .map(|values| [values[0].clone(), values[1].clone(), values[2].clone()])
        .collect())
}

fn mint_command(arguments: MintArguments) -> Result<(), Box<dyn Error>> {
    let policy = arguments.policy.clone().unwrap_or_default();
    let composition = mint(&MintOptions {
        output_directory: arguments.output.clone(),
        composition_id: arguments.composition_id,
        portal_entropy_hex: arguments.portal_entropy_hex,
        contract: arguments.contract,
        protocol: arguments.protocol,
        board: (!arguments.board_servers.is_empty()).then_some(BoardManifest {
            profile: "standard-v1".to_owned(),
            servers: arguments.board_servers,
            policy: policy.clone(),
        }),
        policy: Some(policy),
        channel: arguments.channel,
        entrypoints: arguments.entrypoints,
    })?;
    println!("portal composition written: {}", arguments.output.display());
    println!("composition id: {}", composition.composition_id);
    println!("channel id: {}", composition.channel.id);
    println!("confirmations: {}", composition.policy.confirmations);
    println!("redundancy: {:?}", composition.policy.redundancy.strategy);
    println!("replicas: {}", composition.policy.redundancy.replicas);
    println!("quorum: {}", composition.policy.redundancy.quorum);
    println!("entry points: {}", composition.entrypoints.len());
    Ok(())
}

fn verify_command(composition: PathBuf) -> Result<(), Box<dyn Error>> {
    let composition = verify_composition(&composition)?;
    println!(
        "portal composition verified: {}",
        composition.composition_id
    );
    println!("entry points: {}", composition.entrypoints.len());
    Ok(())
}

fn select_command(arguments: SelectArguments) -> Result<(), Box<dyn Error>> {
    let composition = verify_composition(&arguments.composition)?;
    let entrypoint = composition.entrypoint(&arguments.entrypoint)?;
    println!("composition id: {}", composition.composition_id);
    println!("entry point: {}", entrypoint.name);
    println!("kind: {}", entrypoint.kind);
    println!("target: {}", entrypoint.target);
    println!(
        "protocol: {} {}",
        composition.protocol.identifier, composition.protocol.version
    );
    Ok(())
}
