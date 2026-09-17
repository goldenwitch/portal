#![forbid(unsafe_code)]

use std::{
    error::Error,
    fs,
    io::Write,
    net::SocketAddr,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Instant, SystemTime, UNIX_EPOCH},
};

use bytes::{Buf, Bytes};
use clap::{Args, Parser, Subcommand};
use h3::error::{ConnectionError, StreamError};
use h3_quinn::quinn::{self, crypto::rustls::QuicServerConfig};
use http::{
    header::{HeaderMap, HeaderValue, CONTENT_TYPE},
    Request, Response, StatusCode,
};
use portal::{
    ActionValidity, BoardMovement, ClockRole, Portal, PortalChannel, RendezvousContext,
    WakeTimeAgreement,
};
use portal_compose::verify_composition;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use sha2::{Digest, Sha256};
use tokio::{
    fs as tokio_fs,
    io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt, SeekFrom},
};

mod admin;
mod board;
mod endpoint;
mod evidence;
mod operator;
mod protocol;

pub use board::{
    observed_network_restrictions, probe_board_reads, probe_board_roundtrip, BoardAddressAttempt,
    BoardAddressFamily, BoardAddressOutcome, BoardConfig, BoardNetworkRestriction,
    BoardNodeIdentity, BoardReadObservation, BoardReadState, BoardRoundtripObservation,
};
use board::{run_board, BoardRendezvousProvider};
pub use endpoint::{
    run_rescue_endpoint, run_rescue_endpoint_with_address,
    run_rescue_endpoint_with_address_and_completion_marker,
};
use protocol::{
    AdminProfile, BootImageInstruction, BootImagePlanResponse, CompletionResponse, EvidenceEntry,
    EvidenceResponse, FrameResponse, PartitionImageInstruction, PingRequest, PingResponse,
    RebootResponse, TargetDevice, TargetIdentity, TargetInventoryResponse, TargetPartitionResponse,
    BOOT_IMAGE_ACTION_ID, BOOT_IMAGE_PATH, BOOT_IMAGE_PLAN_HEADER, COMPLETE_ACTION_ID,
    COMPLETE_PATH, EVIDENCE_ACTION_ID, EVIDENCE_PATH, FRAME_ACTION_ID, FRAME_PATH,
    INSTALL_PARTITION_ACTION_ID, INSTALL_PARTITION_PATH, INVENTORY_ACTION_ID, INVENTORY_PATH,
    PARTITION_TARGET_ACTION_ID, PARTITION_TARGET_PATH, PREPARE_BOOT_IMAGE_ACTION_ID,
    PREPARE_BOOT_IMAGE_PATH, REBOOT_ACTION_ID, REBOOT_PATH,
};

const ALPN: &[u8] = b"h3";
const DEFAULT_LISTEN: &str = "127.0.0.1:4545";
const DEFAULT_CERT_PATH: &str = "target/portal-desktop/server.der";
const DEFAULT_BOARD_LISTEN: &str = "127.0.0.1:4646";
const DEFAULT_BOARD_CERT_PATH: &str = "target/portal-desktop/board.der";
const DEFAULT_COMPOSITION_PATH: &str = "target/portal-composition";
const SERVICE_PATH: &str = "https://localhost/portal.v1.Portal/Ping";
const BOOT_IMAGE_URI: &str = "https://localhost/portal.v1.Portal/BootImage";
const INVENTORY_URI: &str = "https://localhost/portal.v1.Portal/InventoryTargets";
const PREPARE_BOOT_IMAGE_URI: &str = "https://localhost/portal.v1.Portal/PrepareBootImage";
const PARTITION_TARGET_URI: &str = "https://localhost/portal.v1.Portal/PartitionTarget";
const INSTALL_PARTITION_URI: &str = "https://localhost/portal.v1.Portal/InstallPartition";
const REBOOT_URI: &str = "https://localhost/portal.v1.Portal/Reboot";
const COMPLETE_URI: &str = "https://localhost/portal.v1.Portal/CompleteVoidFirstBoot";
const EVIDENCE_URI: &str = "https://localhost/portal.v1.Portal/Evidence";
const FRAME_URI: &str = "https://localhost/portal.v1.Portal/Frame";
const SERVICE_PATH_ONLY: &str = "/portal.v1.Portal/Ping";
const SESSION_PROOF_HEADER: &str = "portal-session-proof";
const TIME_PATH: &str = "https://localhost/portal.v1.Portal/Time";
const TIME_CONFIRM_URI: &str = "https://localhost/portal.v1.Portal/Time/Confirm";
const TIME_CONFIRM_PATH: &str = "/portal.v1.Portal/Time/Confirm";
const TIME_OPERATOR_SENT_HEADER: &str = "portal-time-operator-sent-ms";
const TIME_ENDPOINT_RECEIVED_HEADER: &str = "portal-time-endpoint-received-ms";
const TIME_ENDPOINT_SENT_HEADER: &str = "portal-time-endpoint-sent-ms";
const TIME_OPERATOR_RECEIVED_HEADER: &str = "portal-time-operator-received-ms";
const ACTION_ID_HEADER: &str = "portal-action-id";
const ACTION_SEQUENCE_HEADER: &str = "portal-action-sequence";
const ACTION_NOT_BEFORE_HEADER: &str = "portal-action-not-before-ms";
const ACTION_EXPIRES_HEADER: &str = "portal-action-expires-ms";
const BOOT_IMAGE_TARGET_HEADER: &str = "portal-boot-image-target";
const BOOT_IMAGE_TARGET_MODEL_HEADER: &str = "portal-boot-image-target-model";
const BOOT_IMAGE_TARGET_SERIAL_HEADER: &str = "portal-boot-image-target-serial";
const BOOT_IMAGE_TARGET_SIZE_HEADER: &str = "portal-boot-image-target-size";
const TARGET_PATH_HEADER: &str = BOOT_IMAGE_TARGET_HEADER;
const TARGET_MODEL_HEADER: &str = BOOT_IMAGE_TARGET_MODEL_HEADER;
const TARGET_SERIAL_HEADER: &str = BOOT_IMAGE_TARGET_SERIAL_HEADER;
const TARGET_SIZE_HEADER: &str = BOOT_IMAGE_TARGET_SIZE_HEADER;
const PARTITION_DEVICE_HEADER: &str = "portal-partition-device";
const PARTITION_PARENT_HEADER: &str = "portal-partition-parent";
const BOOT_IMAGE_BYTES_HEADER: &str = "portal-boot-image-bytes";
const BOOT_IMAGE_SHA256_HEADER: &str = "portal-boot-image-sha256";
const BOOT_IMAGE_RESULT_HEADER: &str = "portal-boot-image-result";
const TIME_CLOCK_UNCERTAINTY_MILLIS: u64 = 250;
const TIME_AGREEMENT_LIFETIME_MILLIS: u64 = 30_000;

struct PreparedBootImage {
    path: PathBuf,
    bytes: u64,
    sha256: String,
}

pub enum Command {
    Board {
        listen: SocketAddr,
        cert_path: PathBuf,
    },
    Probe {
        board: BoardConfig,
    },
    ProbeRoundtrip {
        board: BoardConfig,
    },
    ProbeWatch {
        board: BoardConfig,
        seconds: u64,
        require_churn: bool,
    },
    Endpoint {
        listen: SocketAddr,
        cert_path: PathBuf,
        board_certificate: Option<PathBuf>,
        composition: PathBuf,
        completion_marker: Option<PathBuf>,
    },
    Operator {
        board_certificate: Option<PathBuf>,
        composition: PathBuf,
        boot_image: Option<PathBuf>,
        target_device: Option<String>,
        inventory_output: Option<PathBuf>,
        partition_target: Option<String>,
        partition_image: Option<PathBuf>,
        partition_device: Option<String>,
        partition_parent: Option<String>,
        complete: bool,
        reboot: bool,
        evidence_output: Option<PathBuf>,
        screenshot_output: Option<PathBuf>,
    },
}

#[derive(Debug, Parser)]
#[command(name = "portal-desktop")]
struct DesktopArguments {
    #[command(subcommand)]
    command: DesktopCommand,
}

#[derive(Debug, Subcommand)]
enum DesktopCommand {
    Board(BoardArguments),
    Probe(HostArguments),
    ProbeRoundtrip(HostArguments),
    Watch(WatchArguments),
    Endpoint(EndpointArguments),
    Operator(OperatorArguments),
}

#[derive(Debug, Args)]
struct BoardArguments {
    #[arg(value_name = "ADDRESS", default_value = DEFAULT_BOARD_LISTEN)]
    listen: SocketAddr,
    #[arg(value_name = "CERTIFICATE", default_value = DEFAULT_BOARD_CERT_PATH)]
    certificate: PathBuf,
}

#[derive(Debug, Args)]
struct HostArguments {
    #[arg(value_name = "HOST")]
    host: String,
}

#[derive(Debug, Args)]
struct WatchArguments {
    #[arg(value_name = "HOST")]
    host: String,
    #[arg(value_name = "SECONDS", default_value_t = 60)]
    seconds: u64,
    #[arg(long)]
    require_churn: bool,
}

#[derive(Debug, Args)]
struct EndpointArguments {
    #[arg(value_name = "ADDRESS", default_value = DEFAULT_LISTEN)]
    listen: SocketAddr,
    #[arg(value_name = "CERTIFICATE", default_value = DEFAULT_CERT_PATH)]
    certificate: PathBuf,
    #[arg(long, value_name = "PATH")]
    board_certificate: Option<PathBuf>,
    #[arg(long, default_value = DEFAULT_COMPOSITION_PATH)]
    composition: PathBuf,
    #[arg(long, value_name = "PATH")]
    completion_marker: Option<PathBuf>,
}

#[derive(Debug, Args)]
struct OperatorArguments {
    #[arg(long, value_name = "PATH")]
    board_certificate: Option<PathBuf>,
    #[arg(long, default_value = DEFAULT_COMPOSITION_PATH)]
    composition: PathBuf,
    #[arg(
        long,
        value_name = "DEVICE",
        conflicts_with_all = [
            "boot_image",
            "target_device",
            "inventory_output",
            "complete",
            "reboot",
            "evidence_output",
            "screenshot_output"
        ]
    )]
    partition_target: Option<String>,
    #[arg(
        long,
        value_name = "PATH",
        requires_all = ["partition_device", "partition_parent"],
        conflicts_with_all = [
            "boot_image",
            "target_device",
            "inventory_output",
            "partition_target",
            "complete",
            "reboot",
            "evidence_output",
            "screenshot_output"
        ]
    )]
    partition_image: Option<PathBuf>,
    #[arg(long, value_name = "DEVICE", requires = "partition_image")]
    partition_device: Option<String>,
    #[arg(long, value_name = "DEVICE", requires = "partition_image")]
    partition_parent: Option<String>,
    #[arg(
        long,
        conflicts_with_all = [
            "boot_image",
            "target_device",
            "inventory_output",
            "reboot",
            "evidence_output",
            "screenshot_output"
        ]
    )]
    complete: bool,
    #[arg(
        long,
        value_name = "PATH",
        requires = "target_device",
        conflicts_with_all = ["evidence_output", "screenshot_output"]
    )]
    boot_image: Option<PathBuf>,
    #[arg(
        long,
        value_name = "DEVICE",
        requires = "boot_image",
        conflicts_with_all = ["evidence_output", "screenshot_output"]
    )]
    target_device: Option<String>,
    #[arg(
        long,
        value_name = "PATH",
        conflicts_with_all = ["boot_image", "target_device", "evidence_output", "screenshot_output"]
    )]
    inventory_output: Option<PathBuf>,
    #[arg(long, requires = "boot_image", conflicts_with_all = ["inventory_output", "evidence_output", "screenshot_output"])]
    reboot: bool,
    #[arg(
        long,
        value_name = "PATH",
        conflicts_with_all = ["boot_image", "target_device", "screenshot_output"]
    )]
    evidence_output: Option<PathBuf>,
    #[arg(
        long,
        value_name = "PATH",
        conflicts_with_all = ["boot_image", "target_device", "evidence_output"]
    )]
    screenshot_output: Option<PathBuf>,
}

pub fn parse_command() -> Result<Command, Box<dyn Error + Send + Sync>> {
    let arguments = match DesktopArguments::try_parse() {
        Ok(arguments) => arguments,
        Err(error) => error.exit(),
    };
    Ok(match arguments.command {
        DesktopCommand::Board(arguments) => Command::Board {
            listen: arguments.listen,
            cert_path: arguments.certificate,
        },
        DesktopCommand::Probe(arguments) => Command::Probe {
            board: BoardConfig::diagnostic_host(arguments.host)?,
        },
        DesktopCommand::ProbeRoundtrip(arguments) => Command::ProbeRoundtrip {
            board: BoardConfig::diagnostic_host(arguments.host)?,
        },
        DesktopCommand::Watch(arguments) => Command::ProbeWatch {
            board: BoardConfig::diagnostic_host(arguments.host)?,
            seconds: arguments.seconds,
            require_churn: arguments.require_churn,
        },
        DesktopCommand::Endpoint(arguments) => Command::Endpoint {
            listen: arguments.listen,
            cert_path: arguments.certificate,
            board_certificate: arguments.board_certificate,
            composition: arguments.composition,
            completion_marker: arguments.completion_marker,
        },
        DesktopCommand::Operator(arguments) => Command::Operator {
            board_certificate: arguments.board_certificate,
            composition: arguments.composition,
            boot_image: arguments.boot_image,
            target_device: arguments.target_device,
            inventory_output: arguments.inventory_output,
            partition_target: arguments.partition_target,
            partition_image: arguments.partition_image,
            partition_device: arguments.partition_device,
            partition_parent: arguments.partition_parent,
            complete: arguments.complete,
            reboot: arguments.reboot,
            evidence_output: arguments.evidence_output,
            screenshot_output: arguments.screenshot_output,
        },
    })
}

pub async fn run(command: Command) -> Result<(), Box<dyn Error + Send + Sync>> {
    match command {
        Command::Board { listen, cert_path } => run_board(listen, &cert_path).await,
        Command::Probe { board } => run_board_probe(&board).await,
        Command::ProbeRoundtrip { board } => run_board_roundtrip_probe(&board).await,
        Command::ProbeWatch {
            board,
            seconds,
            require_churn,
        } => run_board_watch_probe(&board, seconds, require_churn).await,
        Command::Endpoint {
            listen,
            cert_path,
            board_certificate,
            composition,
            completion_marker,
        } => {
            endpoint::run(
                listen,
                listen,
                &cert_path,
                board_certificate.as_deref(),
                &composition,
                completion_marker.as_deref(),
            )
            .await
        }
        Command::Operator {
            board_certificate,
            composition,
            boot_image,
            target_device,
            inventory_output,
            partition_target,
            partition_image,
            partition_device,
            partition_parent,
            complete,
            reboot,
            evidence_output,
            screenshot_output,
        } => {
            operator::run(operator::OperatorOptions {
                board_certificate: board_certificate.as_deref(),
                composition_path: &composition,
                boot_image: boot_image.as_deref(),
                target_device: target_device.as_deref(),
                inventory_output: inventory_output.as_deref(),
                partition_target: partition_target.as_deref(),
                partition_image: partition_image.as_deref(),
                partition_device: partition_device.as_deref(),
                partition_parent: partition_parent.as_deref(),
                complete,
                reboot,
                evidence_output: evidence_output.as_deref(),
                screenshot_output: screenshot_output.as_deref(),
            })
            .await
        }
    }
}

async fn run_board_probe(board: &BoardConfig) -> Result<(), Box<dyn Error + Send + Sync>> {
    println!("board probe origin: {}", probe_origin());
    let mut failed = false;
    for observation in probe_board_reads(board).await? {
        match observation.state {
            BoardReadState::Empty => {
                println!(
                    "board probe node {} endpoint {} ({} {}): empty ({}ms; {}; {})",
                    observation.node.id,
                    observation.node.endpoint,
                    observation.node.server_name,
                    observation.node.address,
                    observation.elapsed_millis,
                    format_restrictions(&observation.attempts),
                    format_attempts(&observation.attempts)
                )
            }
            BoardReadState::Present { bytes } => println!(
                "board probe node {} endpoint {} ({} {}): present ({bytes} bytes, {}ms; {}; {})",
                observation.node.id,
                observation.node.endpoint,
                observation.node.server_name,
                observation.node.address,
                observation.elapsed_millis,
                format_restrictions(&observation.attempts),
                format_attempts(&observation.attempts)
            ),
            BoardReadState::Failed { restriction, error } => {
                eprintln!(
                    "board probe node {} endpoint {} ({} {}): failed ({}ms, primary restriction {}; {}; {}; {})",
                    observation.node.id,
                    observation.node.endpoint,
                    observation.node.server_name,
                    observation.node.address,
                    observation.elapsed_millis,
                    restriction,
                    format_restrictions(&observation.attempts),
                    error,
                    format_attempts(&observation.attempts)
                );
                failed = true;
            }
        }
    }
    if failed {
        return Err("board_read_probe=failed".into());
    }
    println!("board_read_probe=ok");
    Ok(())
}

async fn run_board_roundtrip_probe(
    board: &BoardConfig,
) -> Result<(), Box<dyn Error + Send + Sync>> {
    println!("board round-trip probe origin: {}", probe_origin());
    let timestamp = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
    let process_id = std::process::id();
    let mut payloads = Vec::new();
    for round in 0_u64..2 {
        let mut payload = b"portal-board-synthetic-v1\0".to_vec();
        payload.extend_from_slice(&timestamp.to_le_bytes());
        payload.extend_from_slice(&process_id.to_le_bytes());
        payload.extend_from_slice(&round.to_le_bytes());
        payloads.push(payload);
    }

    for (round, payload) in payloads.iter().enumerate() {
        let observations = probe_board_roundtrip(board, payload).await?;
        println!(
            "BOARD_CHURN_ROUND={} post={} read={}",
            round,
            observations.len(),
            observations.len()
        );
        for observation in observations {
            println!(
                "board round-trip node {} endpoint {} ({} {}): verified ({} bytes, post {}ms, read {}ms; post {}; read {})",
                observation.node.id,
                observation.node.endpoint,
                observation.node.server_name,
                observation.node.address,
                observation.bytes,
                observation.post_elapsed_millis,
                observation.read_elapsed_millis,
                format_attempts(&observation.post_attempts),
                format_attempts(&observation.read_attempts)
            );
        }
    }
    println!("BOARD_CHURN_CHANGED=2");
    println!("board_roundtrip_probe=ok");
    Ok(())
}

async fn run_board_watch_probe(
    board: &BoardConfig,
    seconds: u64,
    require_churn: bool,
) -> Result<(), Box<dyn Error + Send + Sync>> {
    println!("board watch origin: {}", probe_origin());
    let started = Instant::now();
    let mut scan = 0u64;
    let mut previous = std::collections::BTreeMap::new();
    let mut changed_endpoints = std::collections::BTreeSet::new();
    while started.elapsed() < std::time::Duration::from_secs(seconds) {
        let observations = probe_board_reads(board).await?;
        let mut present = 0usize;
        let mut changed = Vec::new();
        let mut failed = 0usize;
        let mut rounds = std::collections::BTreeMap::<u64, usize>::new();
        for observation in observations {
            match observation.state {
                BoardReadState::Present { .. } => {
                    present += 1;
                    if let Some(round) = observation.round {
                        *rounds.entry(round).or_default() += 1;
                    }
                    if let Some(digest) = observation.digest {
                        if previous.get(&observation.node.endpoint) != Some(&digest) {
                            changed.push(match observation.round {
                                Some(round) => format!("{}@{}", observation.node.id, round),
                                None => observation.node.id.clone(),
                            });
                            changed_endpoints.insert(observation.node.endpoint);
                        }
                        previous.insert(observation.node.endpoint, digest);
                    }
                }
                BoardReadState::Failed { .. } => failed += 1,
                BoardReadState::Empty => {}
            }
        }
        if require_churn && changed_endpoints.len() == portal::BOARD_ENDPOINT_COUNT {
            println!("BOARD_WATCH_CHURN=ok endpoints={}", changed_endpoints.len());
            return Ok(());
        }
        println!(
            "board watch scan {scan}: present={present} changed={} changed_total={} failed={failed} elapsed={}ms rounds={} nodes={}",
            changed.len(),
            changed_endpoints.len(),
            started.elapsed().as_millis(),
            if rounds.is_empty() {
                "none".to_owned()
            } else {
                rounds
                    .into_iter()
                    .map(|(round, count)| format!("{round}:{count}"))
                    .collect::<Vec<_>>()
                    .join(",")
            },
            if changed.is_empty() {
                "none".to_owned()
            } else {
                changed.join(",")
            }
        );
        scan = scan.saturating_add(1);
        tokio::time::sleep(std::time::Duration::from_secs(1)).await;
    }
    if require_churn {
        return Err(format!(
            "BOARD_WATCH_CHURN=failed endpoints={}/{}",
            changed_endpoints.len(),
            portal::BOARD_ENDPOINT_COUNT
        )
        .into());
    }
    println!("board_watch=complete scans={scan}");
    Ok(())
}

fn probe_origin() -> String {
    let host = std::env::var("HOSTNAME")
        .or_else(|_| std::env::var("COMPUTERNAME"))
        .unwrap_or_else(|_| "unknown-host".to_owned());
    let runner = std::env::var("RUNNER_NAME").unwrap_or_else(|_| "local".to_owned());
    let environment = if std::env::var_os("WSL_DISTRO_NAME").is_some() {
        "wsl"
    } else {
        std::env::consts::OS
    };
    format!(
        "host={host} environment={environment} os={} arch={} runner={runner}",
        std::env::consts::OS,
        std::env::consts::ARCH
    )
}

fn format_attempts(attempts: &[BoardAddressAttempt]) -> String {
    if attempts.is_empty() {
        return "attempts=none".to_owned();
    }
    let values = attempts
        .iter()
        .map(|attempt| {
            let family = match attempt.family {
                BoardAddressFamily::Ipv4 => "ipv4",
                BoardAddressFamily::Ipv6 => "ipv6",
            };
            let outcome = match &attempt.outcome {
                BoardAddressOutcome::Connected => "connected".to_owned(),
                BoardAddressOutcome::InvalidRemoteAddress => "invalid-remote-address".to_owned(),
                BoardAddressOutcome::LocalBindFailed { error } => {
                    format!("local-bind-failed:{error}")
                }
                BoardAddressOutcome::TimedOut => "udp-timeout".to_owned(),
                BoardAddressOutcome::Failed { error } => format!("failed:{error}"),
            };
            format!(
                "{} {} {}ms {outcome}",
                attempt.address, family, attempt.elapsed_millis
            )
        })
        .collect::<Vec<_>>();
    format!("attempts=[{}]", values.join(", "))
}

fn format_restrictions(attempts: &[BoardAddressAttempt]) -> String {
    let restrictions = observed_network_restrictions(attempts)
        .into_iter()
        .map(|restriction| restriction.to_string())
        .collect::<Vec<_>>();
    if restrictions.is_empty() {
        "restrictions=none".to_owned()
    } else {
        format!("restrictions=[{}]", restrictions.join(","))
    }
}

fn unix_millis() -> Result<i64, Box<dyn Error + Send + Sync>> {
    let duration = SystemTime::now().duration_since(UNIX_EPOCH)?;
    Ok(i64::try_from(duration.as_millis())?)
}

async fn write_evidence_report(
    output_path: &Path,
    evidence: &EvidenceResponse,
) -> Result<(), Box<dyn Error + Send + Sync>> {
    if let Some(parent) = output_path.parent() {
        tokio_fs::create_dir_all(parent).await?;
    }
    let mut report = format!(
        "schema={}\nplatform={}\n",
        evidence.schema(),
        evidence.platform()
    );
    for entry in evidence.entries() {
        let value = entry.value().replace('\n', "\\n").replace('\r', "\\r");
        report.push_str(&format!("{}\t{}\t{}\n", entry.status(), entry.key(), value));
    }
    tokio_fs::write(output_path, report).await?;
    Ok(())
}

async fn write_inventory_report(
    output_path: &Path,
    inventory: &TargetInventoryResponse,
) -> Result<(), Box<dyn Error + Send + Sync>> {
    if let Some(parent) = output_path.parent() {
        tokio_fs::create_dir_all(parent).await?;
    }
    let mut report = format!(
        "schema=portal.target-inventory.v1\nsource={}\ncomplete={}\n",
        inventory.source(),
        inventory.complete()
    );
    report.push_str(
        "path\tmodel\tserial\tsize_bytes\tremovable\tmounted\tholders\twhole_disk\teligible\treason\n",
    );
    for device in inventory.devices() {
        report.push_str(&format!(
            "{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\n",
            device.path(),
            device.model().replace('\t', " "),
            device.serial().replace('\t', " "),
            device.size_bytes(),
            device.removable(),
            device.mounted(),
            device.holders(),
            device.whole_disk(),
            device.eligible(),
            device.reason().replace('\t', " ")
        ));
    }
    tokio_fs::write(output_path, report).await?;
    Ok(())
}

async fn write_frame_report(
    output_path: &Path,
    frame: &FrameResponse,
) -> Result<(), Box<dyn Error + Send + Sync>> {
    if let Some(parent) = output_path.parent() {
        tokio_fs::create_dir_all(parent).await?;
    }
    tokio_fs::write(output_path, frame.image()).await?;
    Ok(())
}

async fn prepare_boot_image(
    path: &Path,
) -> Result<PreparedBootImage, Box<dyn Error + Send + Sync>> {
    let metadata = tokio_fs::metadata(path).await?;
    if !metadata.is_file() {
        return Err(format!("boot-image path is not a file: {}", path.display()).into());
    }
    let mut image_file = tokio_fs::File::open(path).await?;
    let mut image_digest = Sha256::new();
    let mut buffer = vec![0u8; 1024 * 1024];
    loop {
        let read = image_file.read(&mut buffer).await?;
        if read == 0 {
            break;
        }
        image_digest.update(&buffer[..read]);
    }
    Ok(PreparedBootImage {
        path: path.to_path_buf(),
        bytes: metadata.len(),
        sha256: hex_digest(&image_digest.finalize()),
    })
}

fn hex_digest(digest: &[u8]) -> String {
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn header_text(headers: &HeaderMap, name: &str) -> Result<String, Box<dyn Error + Send + Sync>> {
    Ok(headers
        .get(name)
        .ok_or_else(|| format!("missing header: {name}"))?
        .to_str()?
        .to_owned())
}

fn header_i64(headers: &HeaderMap, name: &str) -> Result<i64, Box<dyn Error + Send + Sync>> {
    Ok(header_text(headers, name)?.parse()?)
}

fn header_u64(headers: &HeaderMap, name: &str) -> Result<u64, Box<dyn Error + Send + Sync>> {
    Ok(header_text(headers, name)?.parse()?)
}

fn server_config(
) -> Result<(quinn::ServerConfig, CertificateDer<'static>), Box<dyn Error + Send + Sync>> {
    let certified = rcgen::generate_simple_self_signed(vec!["localhost".to_owned()])?;
    let certificate = certified.cert.der().clone();
    let private_key = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(
        certified.signing_key.serialize_der(),
    ));
    let mut tls_config = rustls::ServerConfig::builder()
        .with_no_client_auth()
        .with_single_cert(vec![certificate.clone()], private_key)?;
    tls_config.alpn_protocols = vec![ALPN.to_vec()];
    let server_config =
        quinn::ServerConfig::with_crypto(Arc::new(QuicServerConfig::try_from(tls_config)?));
    Ok((server_config, certificate))
}

fn client_config(
    rendezvous: &RendezvousContext,
) -> Result<quinn::ClientConfig, Box<dyn Error + Send + Sync>> {
    let certificate = CertificateDer::from(rendezvous.certificate_der().to_owned());
    let mut roots = rustls::RootCertStore::empty();
    roots.add(certificate)?;
    let mut tls_config = rustls::ClientConfig::builder()
        .with_root_certificates(roots)
        .with_no_client_auth();
    tls_config.alpn_protocols = vec![ALPN.to_vec()];
    Ok(quinn::ClientConfig::new(Arc::new(
        quinn::crypto::rustls::QuicClientConfig::try_from(tls_config)?,
    )))
}

fn public_client_config(
    _server_name: &str,
) -> Result<quinn::ClientConfig, Box<dyn Error + Send + Sync>> {
    let mut roots = rustls::RootCertStore::empty();
    roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    let mut tls_config = rustls::ClientConfig::builder()
        .with_root_certificates(roots)
        .with_no_client_auth();
    tls_config.alpn_protocols = vec![ALPN.to_vec()];
    Ok(quinn::ClientConfig::new(Arc::new(
        quinn::crypto::rustls::QuicClientConfig::try_from(tls_config)?,
    )))
}

fn write_certificate(
    path: &Path,
    certificate: &CertificateDer<'_>,
) -> Result<(), Box<dyn Error + Send + Sync>> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(path, certificate.as_ref())?;
    Ok(())
}

async fn collect_server_body<S>(
    stream: &mut h3::server::RequestStream<S, Bytes>,
) -> Result<Vec<u8>, StreamError>
where
    S: h3::quic::RecvStream,
{
    let mut body = Vec::new();
    while let Some(chunk) = stream.recv_data().await? {
        body.extend_from_slice(chunk.chunk());
    }
    Ok(body)
}

async fn collect_client_body<S>(
    stream: &mut h3::client::RequestStream<S, Bytes>,
) -> Result<Vec<u8>, StreamError>
where
    S: h3::quic::RecvStream,
{
    let mut body = Vec::new();
    while let Some(chunk) = stream.recv_data().await? {
        body.extend_from_slice(chunk.chunk());
    }
    Ok(body)
}

#[cfg(test)]
mod cli_tests {
    use super::*;

    #[test]
    fn endpoint_cli_accepts_composition_before_optional_positionals() {
        let arguments = DesktopArguments::try_parse_from([
            "portal-desktop",
            "endpoint",
            "--composition",
            "target/portal-composition",
        ])
        .unwrap();

        let DesktopCommand::Endpoint(arguments) = arguments.command else {
            panic!("expected endpoint command");
        };
        assert_eq!(arguments.listen, DEFAULT_LISTEN.parse().unwrap());
        assert_eq!(arguments.certificate, PathBuf::from(DEFAULT_CERT_PATH));
        assert_eq!(
            arguments.composition,
            PathBuf::from("target/portal-composition")
        );
    }

    #[test]
    fn operator_cli_accepts_boot_image_instruction() {
        let arguments = DesktopArguments::try_parse_from([
            "portal-desktop",
            "operator",
            "--composition",
            "target/portal-composition",
            "--boot-image",
            "C:/Temp/void.img",
            "--target-device",
            "/dev/nvme0n1",
        ])
        .unwrap();

        let DesktopCommand::Operator(arguments) = arguments.command else {
            panic!("expected operator command");
        };
        assert_eq!(
            arguments.boot_image,
            Some(PathBuf::from("C:/Temp/void.img"))
        );
        assert_eq!(arguments.target_device.as_deref(), Some("/dev/nvme0n1"));
    }

    #[test]
    fn operator_cli_accepts_evidence_output() {
        let arguments = DesktopArguments::try_parse_from([
            "portal-desktop",
            "operator",
            "--composition",
            "target/portal-composition",
            "--evidence-output",
            "target/evidence.tsv",
        ])
        .unwrap();

        let DesktopCommand::Operator(arguments) = arguments.command else {
            panic!("expected operator command");
        };
        assert_eq!(
            arguments.evidence_output,
            Some(PathBuf::from("target/evidence.tsv"))
        );
        assert_eq!(arguments.boot_image, None);
        assert_eq!(arguments.target_device, None);
    }

    #[test]
    fn operator_cli_accepts_screenshot_output() {
        let arguments = DesktopArguments::try_parse_from([
            "portal-desktop",
            "operator",
            "--composition",
            "target/portal-composition",
            "--screenshot-output",
            "target/rescue.ppm",
        ])
        .unwrap();

        let DesktopCommand::Operator(arguments) = arguments.command else {
            panic!("expected operator command");
        };
        assert_eq!(
            arguments.screenshot_output,
            Some(PathBuf::from("target/rescue.ppm"))
        );
        assert_eq!(arguments.evidence_output, None);
        assert_eq!(arguments.boot_image, None);
    }
}
