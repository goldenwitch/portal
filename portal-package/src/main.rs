#![forbid(unsafe_code)]

use std::{env, error::Error, path::PathBuf};

use portal_compose::{
    mint, verify_composition, BoardManifest, BoardPolicyManifest, BoardServerManifest,
    ChannelManifest, ExecutionEntryPoint, MintOptions, ProtocolManifest, RedundancyManifest,
    RedundancyStrategy,
};

fn main() -> Result<(), Box<dyn Error>> {
    let mut arguments = env::args().skip(1);
    let command = arguments.next().ok_or_else(usage)?;
    match command.as_str() {
        "mint" | "compose" => mint_command(parse_mint_arguments(&mut arguments)?),
        "verify" => verify_command(parse_composition_path(&mut arguments)?),
        "select" => select_command(parse_select_arguments(&mut arguments)?),
        "help" | "--help" | "-h" => {
            print_usage();
            Ok(())
        }
        _ => Err(usage().into()),
    }
}

struct MintArguments {
    output: PathBuf,
    composition_id: Option<String>,
    portal_entropy_hex: Option<String>,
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

fn parse_mint_arguments(
    arguments: &mut impl Iterator<Item = String>,
) -> Result<MintArguments, Box<dyn Error>> {
    let mut output = None;
    let mut composition_id = None;
    let mut portal_entropy_hex = None;
    let mut protocol = ProtocolManifest::default();
    let mut board_servers = Vec::new();
    let mut channel_id = "portal-target".to_owned();
    let mut channel_domain = "portal.wake.v1".to_owned();
    let mut confirmations = 3usize;
    let mut redundancy_quorum = 3usize;
    let mut redundancy_replicas = portal::BOARD_ENDPOINT_COUNT;
    let mut redundancy_strategy = RedundancyStrategy::FullPacketReplicationV1;
    let mut entrypoints = Vec::new();

    while let Some(argument) = arguments.next() {
        match argument.as_str() {
            "--output" => output = Some(PathBuf::from(next_value(arguments, "--output")?)),
            "--composition-id" => composition_id = Some(next_value(arguments, "--composition-id")?),
            "--portal-entropy" => {
                portal_entropy_hex = Some(next_value(arguments, "--portal-entropy")?)
            }
            "--protocol-id" => protocol.identifier = next_value(arguments, "--protocol-id")?,
            "--protocol-version" => protocol.version = next_value(arguments, "--protocol-version")?,
            "--encoding" => protocol.encoding = next_value(arguments, "--encoding")?,
            "--board-server" => {
                board_servers.push(BoardServerManifest {
                    id: next_value(arguments, "--board-server id")?,
                    address: next_value(arguments, "--board-server address")?,
                    server_name: next_value(arguments, "--board-server name")?,
                });
            }
            "--channel-id" => channel_id = next_value(arguments, "--channel-id")?,
            "--channel-domain" => channel_domain = next_value(arguments, "--channel-domain")?,
            "--confirmations" | "--required-rounds" => {
                confirmations = next_value(arguments, "--confirmations")?.parse()?
            }
            "--redundancy-quorum" => {
                redundancy_quorum = next_value(arguments, "--redundancy-quorum")?.parse()?
            }
            "--redundancy-replicas" => {
                redundancy_replicas = next_value(arguments, "--redundancy-replicas")?.parse()?
            }
            "--redundancy-strategy" => {
                let strategy = next_value(arguments, "--redundancy-strategy")?;
                if strategy != "full-packet-replication-v1" {
                    return Err(format!("unsupported redundancy strategy: {strategy}").into());
                }
                redundancy_strategy = RedundancyStrategy::FullPacketReplicationV1;
            }
            "--entrypoint" => {
                entrypoints.push(ExecutionEntryPoint {
                    name: next_value(arguments, "--entrypoint name")?,
                    kind: next_value(arguments, "--entrypoint kind")?,
                    target: next_value(arguments, "--entrypoint target")?,
                });
            }
            "--help" | "-h" => {
                print_usage();
                return Err("help requested".into());
            }
            _ => return Err(format!("unknown mint option: {argument}").into()),
        }
    }

    Ok(MintArguments {
        output: output.ok_or("--output is required")?,
        composition_id,
        portal_entropy_hex,
        protocol,
        board_servers,
        channel: Some(ChannelManifest {
            id: channel_id,
            domain: channel_domain,
        }),
        policy: Some(BoardPolicyManifest {
            confirmations,
            redundancy: RedundancyManifest {
                strategy: redundancy_strategy,
                replicas: redundancy_replicas,
                quorum: redundancy_quorum,
            },
        }),
        entrypoints,
    })
}

fn parse_composition_path(
    arguments: &mut impl Iterator<Item = String>,
) -> Result<PathBuf, Box<dyn Error>> {
    let mut composition = None;
    while let Some(argument) = arguments.next() {
        match argument.as_str() {
            "--composition" => {
                composition = Some(PathBuf::from(next_value(arguments, "--composition")?));
            }
            "--help" | "-h" => {
                print_usage();
                return Err("help requested".into());
            }
            _ => return Err(format!("unknown option: {argument}").into()),
        }
    }
    composition.ok_or_else(|| "--composition is required".into())
}

fn parse_select_arguments(
    arguments: &mut impl Iterator<Item = String>,
) -> Result<SelectArguments, Box<dyn Error>> {
    let mut composition = None;
    let mut entrypoint = None;
    while let Some(argument) = arguments.next() {
        match argument.as_str() {
            "--composition" => {
                composition = Some(PathBuf::from(next_value(arguments, "--composition")?));
            }
            "--entrypoint" => entrypoint = Some(next_value(arguments, "--entrypoint")?),
            "--help" | "-h" => {
                print_usage();
                return Err("help requested".into());
            }
            _ => return Err(format!("unknown select option: {argument}").into()),
        }
    }
    Ok(SelectArguments {
        composition: composition.ok_or("--composition is required")?,
        entrypoint: entrypoint.ok_or("--entrypoint is required")?,
    })
}

fn next_value(
    arguments: &mut impl Iterator<Item = String>,
    name: &str,
) -> Result<String, Box<dyn Error>> {
    arguments
        .next()
        .ok_or_else(|| format!("{name} needs a value").into())
}

fn mint_command(arguments: MintArguments) -> Result<(), Box<dyn Error>> {
    let policy = arguments.policy.clone().unwrap_or_default();
    let composition = mint(&MintOptions {
        output_directory: arguments.output.clone(),
        composition_id: arguments.composition_id,
        portal_entropy_hex: arguments.portal_entropy_hex,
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

fn usage() -> String {
    "use `portal-compose --help` for usage".to_owned()
}

fn print_usage() {
    println!(
        "portal-compose mint --output DIR [--composition-id ID] [--board-server ID ADDRESS SERVER_NAME]... [--channel-id ID] [--channel-domain DOMAIN] [--confirmations N] [--redundancy-strategy full-packet-replication-v1] [--redundancy-replicas N] [--redundancy-quorum N] [--protocol-id ID] [--protocol-version VERSION] [--encoding ENCODING] --entrypoint NAME KIND TARGET"
    );
    println!("portal-compose verify --composition DIR");
    println!("portal-compose select --composition DIR --entrypoint NAME");
}
