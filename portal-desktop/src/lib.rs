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

#[cfg(target_os = "linux")]
use std::process::Command as ProcessCommand;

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
use tokio::{fs as tokio_fs, io::AsyncReadExt, io::AsyncWriteExt};

mod board;
mod protocol;

pub use board::{
    observed_network_restrictions, probe_board_reads, probe_board_roundtrip, BoardAddressAttempt,
    BoardAddressFamily, BoardAddressOutcome, BoardConfig, BoardNetworkRestriction,
    BoardNodeIdentity, BoardReadObservation, BoardReadState, BoardRoundtripObservation,
};
use board::{run_board, BoardRendezvousProvider};
use protocol::{
    AdminProfile, BootImageInstruction, EvidenceEntry, EvidenceResponse, FrameResponse,
    PingRequest, PingResponse, BOOT_IMAGE_ACTION_ID, BOOT_IMAGE_PATH, EVIDENCE_ACTION_ID,
    EVIDENCE_PATH, FRAME_ACTION_ID, FRAME_PATH,
};

const ALPN: &[u8] = b"h3";
const DEFAULT_LISTEN: &str = "127.0.0.1:4545";
const DEFAULT_CERT_PATH: &str = "target/portal-desktop/server.der";
const DEFAULT_BOARD_LISTEN: &str = "127.0.0.1:4646";
const DEFAULT_BOARD_CERT_PATH: &str = "target/portal-desktop/board.der";
const DEFAULT_COMPOSITION_PATH: &str = "target/portal-composition";
const SERVICE_PATH: &str = "https://localhost/portal.v1.Portal/Ping";
const BOOT_IMAGE_URI: &str = "https://localhost/portal.v1.Portal/BootImage";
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
    },
    Operator {
        board_certificate: Option<PathBuf>,
        composition: PathBuf,
        boot_image: Option<PathBuf>,
        target_device: Option<String>,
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
}

#[derive(Debug, Args)]
struct OperatorArguments {
    #[arg(long, value_name = "PATH")]
    board_certificate: Option<PathBuf>,
    #[arg(long, default_value = DEFAULT_COMPOSITION_PATH)]
    composition: PathBuf,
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
        },
        DesktopCommand::Operator(arguments) => Command::Operator {
            board_certificate: arguments.board_certificate,
            composition: arguments.composition,
            boot_image: arguments.boot_image,
            target_device: arguments.target_device,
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
        } => {
            run_endpoint(
                listen,
                listen,
                &cert_path,
                board_certificate.as_deref(),
                &composition,
            )
            .await
        }
        Command::Operator {
            board_certificate,
            composition,
            boot_image,
            target_device,
            evidence_output,
            screenshot_output,
        } => {
            run_operator(
                board_certificate.as_deref(),
                &composition,
                boot_image.as_deref(),
                target_device.as_deref(),
                evidence_output.as_deref(),
                screenshot_output.as_deref(),
            )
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

pub async fn run_rescue_endpoint(
    listen: SocketAddr,
    cert_path: &Path,
    board_certificate: Option<&Path>,
    composition_path: &Path,
) -> Result<(), Box<dyn Error + Send + Sync>> {
    run_rescue_endpoint_with_address(
        listen,
        listen,
        cert_path,
        board_certificate,
        composition_path,
    )
    .await
}

pub async fn run_rescue_endpoint_with_address(
    listen: SocketAddr,
    rendezvous_address: SocketAddr,
    cert_path: &Path,
    board_certificate: Option<&Path>,
    composition_path: &Path,
) -> Result<(), Box<dyn Error + Send + Sync>> {
    run_endpoint(
        listen,
        rendezvous_address,
        cert_path,
        board_certificate,
        composition_path,
    )
    .await
}

async fn run_endpoint(
    listen: SocketAddr,
    rendezvous_address: SocketAddr,
    cert_path: &Path,
    board_certificate: Option<&Path>,
    composition_path: &Path,
) -> Result<(), Box<dyn Error + Send + Sync>> {
    let composition = verify_composition(composition_path)?;
    let channel = composition.channel.channel(
        &composition.portal_entropy_hex,
        composition.policy.confirmations,
    )?;
    let board = BoardConfig::from_manifest(&composition.board, board_certificate)?;
    let portal = Portal::new();
    let (server_config, certificate) = server_config()?;
    write_certificate(cert_path, &certificate)?;
    let rendezvous = RendezvousContext::new(
        rendezvous_address.to_string(),
        "localhost",
        certificate.as_ref().to_vec(),
    )?;
    let session_nonce = rendezvous.session_nonce().to_vec();
    let endpoint = quinn::Endpoint::server(server_config, listen)?;
    let mut provider = BoardRendezvousProvider::from_config(&board, channel.clone())?;
    let announcement = rendezvous.clone();
    let mut publish_handle = Some(tokio::spawn(async move {
        provider.publish_forever(&announcement).await
    }));
    let session = BoardMovement::new()
        .negotiate(rendezvous)
        .begin_tunnel()
        .bind(AdminProfile::new()?);
    println!("portal endpoint phase: {:?}", portal.phase());
    println!("PORTAL_BOARD_POLICY_SOURCE=verified-manifest");
    println!(
        "PORTAL_BOARD_REPLICATION=full-packet-replication-v1 quorum={}",
        composition.policy.redundancy.quorum
    );
    println!("endpoint protocol: {}", session.hint().identifier());
    println!("endpoint rendezvous: {}", session.rendezvous().address());
    println!("endpoint listening on {listen}");
    println!("PORTAL_ENDPOINT_READY=1");
    println!("endpoint certificate: {}", cert_path.display());
    std::io::stdout().flush()?;

    let session_result = loop {
        let Some(incoming) = endpoint.accept().await else {
            break Err("endpoint closed".into());
        };
        let connection = match incoming.await {
            Ok(connection) => connection,
            Err(error) => {
                eprintln!("endpoint handshake failed: {error}");
                println!("PORTAL_ENDPOINT_RETRY=1");
                continue;
            }
        };
        println!("endpoint accepted {}", connection.remote_address());
        println!("PORTAL_ENDPOINT_ACCEPTED=1");
        std::io::stdout().flush()?;
        match handle_endpoint_connection(connection, &channel, &session_nonce).await {
            Ok(()) => break Ok(()),
            Err(error) => {
                eprintln!("endpoint connection failed: {error}");
                println!("PORTAL_ENDPOINT_RETRY=1");
            }
        }
    };
    if let Some(handle) = publish_handle.take() {
        handle.abort();
        println!("PORTAL_BOARD_PUBLISH=stopped after tunnel establishment");
    }
    endpoint.wait_idle().await;
    session_result
}

async fn handle_endpoint_connection(
    connection: quinn::Connection,
    channel: &PortalChannel,
    session_nonce: &[u8],
) -> Result<(), Box<dyn Error + Send + Sync>> {
    let mut h3_connection =
        h3::server::Connection::new(h3_quinn::Connection::new(connection)).await?;
    let Some(time_resolver) = h3_connection.accept().await? else {
        return Err("HTTP/3 connection closed before the request".into());
    };
    let (endpoint_received, endpoint_sent) =
        handle_time_request(time_resolver, channel, session_nonce).await?;
    let Some(time_confirmation_resolver) = h3_connection.accept().await? else {
        return Err("HTTP/3 connection closed before time confirmation".into());
    };
    let agreement = handle_time_confirmation(
        time_confirmation_resolver,
        channel,
        session_nonce,
        endpoint_received,
        endpoint_sent,
    )
    .await?;
    println!("PORTAL_TIME_AGREEMENT=established");
    let Some(action_resolver) = h3_connection.accept().await? else {
        return Err("HTTP/3 connection closed before the action request".into());
    };

    handle_request(action_resolver, channel, &agreement).await?;
    println!("PORTAL_RESPONSE_FLUSH=begin");
    println!("PORTAL_RESPONSE_FLUSH=complete");
    match h3_connection.accept().await {
        Ok(Some(_)) => Err("received an unexpected HTTP/3 request after the action".into()),
        Ok(None) => Ok(()),
        Err(error) if error.is_h3_no_error() => Ok(()),
        Err(error) => Err(error.into()),
    }
}

async fn handle_request<C>(
    resolver: h3::server::RequestResolver<C, Bytes>,
    channel: &PortalChannel,
    agreement: &WakeTimeAgreement,
) -> Result<(), Box<dyn Error + Send + Sync>>
where
    C: h3::quic::Connection<Bytes>,
    C::BidiStream: h3::quic::BidiStream<Bytes>,
{
    let (request, mut stream) = resolver.resolve_request().await?;
    let provided_proof = request
        .headers()
        .get(SESSION_PROOF_HEADER)
        .ok_or("missing operator session proof")?
        .to_str()?;
    let expected_proof = channel.session_proof_hex(agreement.session_nonce(), "operator");
    if provided_proof != expected_proof {
        return Err("operator session proof was invalid".into());
    }
    let action = ActionValidity::new(
        header_text(request.headers(), ACTION_ID_HEADER)?,
        header_u64(request.headers(), ACTION_SEQUENCE_HEADER)?,
        agreement.session_nonce(),
        header_i64(request.headers(), ACTION_NOT_BEFORE_HEADER)?,
        header_i64(request.headers(), ACTION_EXPIRES_HEADER)?,
    )?;
    let endpoint_now = unix_millis()?;
    if let Err(error) = agreement.accepts_action(&action, ClockRole::Endpoint, endpoint_now) {
        let shared_window = agreement.shared_window(ClockRole::Endpoint, endpoint_now)?;
        eprintln!(
            "PORTAL_ACTION_REJECT reason={error} now={endpoint_now} shared={}..{} action={}..{} offset={} uncertainty={} valid_until={}",
            shared_window.earliest_millis(),
            shared_window.latest_millis(),
            action.not_before_millis(),
            action.expires_at_millis(),
            agreement.endpoint_offset_millis(),
            agreement.uncertainty_millis(),
            agreement.valid_until_shared_millis()
        );
        return Err(error.into());
    }
    match request.uri().path() {
        SERVICE_PATH_ONLY => {
            if action.action_id() != "portal.ping" {
                return Err("Ping request used the wrong action id".into());
            }
            let request_body = collect_server_body(&mut stream).await?;
            let request_message = PingRequest::decode_grpc_frame(&request_body)
                .map_err(|error| format!("invalid Ping request: {error:?}"))?;
            let response_message =
                PingResponse::new(format!("endpoint received: {}", request_message.message()));

            let response = Response::builder()
                .status(StatusCode::OK)
                .header(CONTENT_TYPE, "application/grpc")
                .header(
                    "portal-session-proof",
                    channel.session_proof_hex(agreement.session_nonce(), "endpoint"),
                )
                .body(())?;
            stream.send_response(response).await?;
            stream
                .send_data(Bytes::from(response_message.encode_grpc_frame()))
                .await?;

            let mut trailers = HeaderMap::new();
            trailers.insert("grpc-status", HeaderValue::from_static("0"));
            stream.send_trailers(trailers).await?;
            finish_server_stream(&mut stream).await?;
            println!(
                "endpoint served {} {}",
                request.method(),
                request.uri().path()
            );
        }
        BOOT_IMAGE_PATH => {
            if action.action_id() != BOOT_IMAGE_ACTION_ID {
                return Err("boot-image request used the wrong action id".into());
            }
            let instruction = BootImageInstruction::new(
                header_text(request.headers(), BOOT_IMAGE_TARGET_HEADER)?,
                header_u64(request.headers(), BOOT_IMAGE_BYTES_HEADER)?,
                header_text(request.headers(), BOOT_IMAGE_SHA256_HEADER)?,
            )
            .map_err(|error| format!("invalid boot-image instruction: {error:?}"))?;
            write_boot_image(&mut stream, &instruction).await?;

            let response = Response::builder()
                .status(StatusCode::OK)
                .header(CONTENT_TYPE, "application/octet-stream")
                .header(
                    SESSION_PROOF_HEADER,
                    channel.session_proof_hex(agreement.session_nonce(), "endpoint"),
                )
                .header(BOOT_IMAGE_RESULT_HEADER, "written")
                .header(BOOT_IMAGE_TARGET_HEADER, instruction.target())
                .header(
                    BOOT_IMAGE_BYTES_HEADER,
                    instruction.image_bytes().to_string(),
                )
                .header(BOOT_IMAGE_SHA256_HEADER, instruction.image_sha256())
                .body(())?;
            stream.send_response(response).await?;
            finish_server_stream(&mut stream).await?;
            println!(
                "endpoint wrote boot image target={} bytes={} sha256={}",
                instruction.target(),
                instruction.image_bytes(),
                instruction.image_sha256()
            );
        }
        EVIDENCE_PATH => {
            if action.action_id() != EVIDENCE_ACTION_ID {
                return Err("evidence request used the wrong action id".into());
            }
            let request_body = collect_server_body(&mut stream).await?;
            if !request_body.is_empty() {
                return Err("evidence request must not contain a body".into());
            }
            let evidence = collect_evidence();
            let response = Response::builder()
                .status(StatusCode::OK)
                .header(CONTENT_TYPE, "application/grpc")
                .header(
                    SESSION_PROOF_HEADER,
                    channel.session_proof_hex(agreement.session_nonce(), "endpoint"),
                )
                .body(())?;
            stream.send_response(response).await?;
            stream
                .send_data(Bytes::from(evidence.encode_grpc_frame()))
                .await?;
            let mut trailers = HeaderMap::new();
            trailers.insert("grpc-status", HeaderValue::from_static("0"));
            stream.send_trailers(trailers).await?;
            finish_server_stream(&mut stream).await?;
            println!(
                "endpoint collected evidence platform={} entries={}",
                evidence.platform(),
                evidence.entries().len()
            );
        }
        FRAME_PATH => {
            if action.action_id() != FRAME_ACTION_ID {
                return Err("frame request used the wrong action id".into());
            }
            let request_body = collect_server_body(&mut stream).await?;
            if !request_body.is_empty() {
                return Err("frame request must not contain a body".into());
            }
            let frame = capture_frame().await;
            let response = Response::builder()
                .status(StatusCode::OK)
                .header(CONTENT_TYPE, "application/grpc")
                .header(
                    SESSION_PROOF_HEADER,
                    channel.session_proof_hex(agreement.session_nonce(), "endpoint"),
                )
                .body(())?;
            stream.send_response(response).await?;
            stream
                .send_data(Bytes::from(frame.encode_grpc_frame()))
                .await?;
            let mut trailers = HeaderMap::new();
            trailers.insert("grpc-status", HeaderValue::from_static("0"));
            stream.send_trailers(trailers).await?;
            finish_server_stream(&mut stream).await?;
            println!(
                "endpoint captured frame status={} width={} height={}",
                frame.status(),
                frame.width(),
                frame.height()
            );
        }
        path => return Err(format!("unsupported Portal request path: {path}").into()),
    }
    Ok(())
}

const MAX_EVIDENCE_VALUE_BYTES: usize = 64 * 1024;

fn collect_evidence() -> EvidenceResponse {
    #[cfg(target_os = "linux")]
    {
        collect_linux_evidence()
    }
    #[cfg(not(target_os = "linux"))]
    {
        let mut response = EvidenceResponse::new(std::env::consts::OS);
        add_evidence(
            &mut response,
            "platform",
            std::env::consts::OS,
            "unsupported-runtime",
        );
        response
    }
}

async fn capture_frame() -> FrameResponse {
    #[cfg(target_os = "linux")]
    {
        match capture_linux_frame().await {
            Ok(frame) => frame,
            Err(error) => FrameResponse::unavailable(error.to_string()),
        }
    }
    #[cfg(not(target_os = "linux"))]
    {
        FrameResponse::unavailable("frame capture is only supported on Linux rescue runtimes")
    }
}

#[cfg(target_os = "linux")]
async fn capture_linux_frame() -> Result<FrameResponse, Box<dyn Error + Send + Sync>> {
    const MAX_FRAMEBUFFER_BYTES: usize = 64 * 1024 * 1024;

    let dimensions = tokio_fs::read_to_string("/sys/class/graphics/fb0/virtual_size").await?;
    let (width, height) = dimensions
        .trim()
        .split_once(',')
        .ok_or("framebuffer virtual_size is invalid")?;
    let width: usize = width.parse()?;
    let height: usize = height.parse()?;
    if width == 0 || height == 0 {
        return Err("framebuffer dimensions are empty".into());
    }
    let bits_per_pixel: usize = tokio_fs::read_to_string("/sys/class/graphics/fb0/bits_per_pixel")
        .await?
        .trim()
        .parse()?;
    let bytes_per_pixel = bits_per_pixel.div_ceil(8);
    if !matches!(bits_per_pixel, 8 | 16 | 24 | 32) {
        return Err(format!("unsupported framebuffer depth: {bits_per_pixel}").into());
    }
    let stride = match tokio_fs::read_to_string("/sys/class/graphics/fb0/stride").await {
        Ok(value) => value.trim().parse()?,
        Err(_) => width
            .checked_mul(bytes_per_pixel)
            .ok_or("framebuffer stride overflowed")?,
    };
    let source_bytes = stride
        .checked_mul(height)
        .ok_or("framebuffer size overflowed")?;
    let image_bytes = width
        .checked_mul(height)
        .and_then(|pixels| pixels.checked_mul(3))
        .ok_or("screenshot size overflowed")?;
    if source_bytes > MAX_FRAMEBUFFER_BYTES || image_bytes > MAX_FRAMEBUFFER_BYTES {
        return Err("framebuffer is larger than the capture limit".into());
    }
    if stride < width.saturating_mul(bytes_per_pixel) {
        return Err("framebuffer stride is smaller than one visible row".into());
    }

    let framebuffer = tokio_fs::File::open("/dev/fb0").await?;
    let mut source = Vec::with_capacity(source_bytes);
    framebuffer
        .take((source_bytes as u64).saturating_add(1))
        .read_to_end(&mut source)
        .await?;
    if source.len() < source_bytes {
        return Err(format!(
            "framebuffer ended at {} bytes; expected {source_bytes}",
            source.len()
        )
        .into());
    }

    let header = format!("P6\n{width} {height}\n255\n");
    let mut ppm = Vec::with_capacity(header.len() + image_bytes);
    ppm.extend_from_slice(header.as_bytes());
    for row in 0..height {
        let row_start = row * stride;
        for column in 0..width {
            let pixel_start = row_start + column * bytes_per_pixel;
            let (red, green, blue) = match bits_per_pixel {
                32 => (
                    source[pixel_start + 2],
                    source[pixel_start + 1],
                    source[pixel_start],
                ),
                24 => (
                    source[pixel_start + 2],
                    source[pixel_start + 1],
                    source[pixel_start],
                ),
                16 => {
                    let value = u16::from_le_bytes([source[pixel_start], source[pixel_start + 1]]);
                    (
                        ((value >> 11) as u32 * 255 / 31) as u8,
                        (((value >> 5) & 0x3f) as u32 * 255 / 63) as u8,
                        ((value & 0x1f) as u32 * 255 / 31) as u8,
                    )
                }
                8 => {
                    let value = source[pixel_start];
                    (value, value, value)
                }
                _ => unreachable!(),
            };
            ppm.extend_from_slice(&[red, green, blue]);
        }
    }
    Ok(FrameResponse::ok(width as u32, height as u32, ppm))
}

fn add_evidence(
    response: &mut EvidenceResponse,
    key: &str,
    value: impl Into<String>,
    status: &str,
) {
    let mut value = value.into();
    if value.len() > MAX_EVIDENCE_VALUE_BYTES {
        value.truncate(MAX_EVIDENCE_VALUE_BYTES);
        value.push_str("\n[truncated]");
    }
    response.add(EvidenceEntry::new(key, value, status));
}

#[cfg(target_os = "linux")]
fn collect_linux_evidence() -> EvidenceResponse {
    let mut response = EvidenceResponse::new("linux-rescue");
    collect_file_evidence(
        &mut response,
        "kernel.release",
        "/proc/sys/kernel/osrelease",
    );
    collect_file_evidence(&mut response, "kernel.cmdline", "/proc/cmdline");
    collect_file_evidence(&mut response, "system.mounts", "/proc/mounts");
    collect_file_evidence(&mut response, "system.uptime", "/proc/uptime");
    collect_file_evidence(&mut response, "system.memory", "/proc/meminfo");
    collect_command_evidence(&mut response, "kernel.dmesg", "/bin/dmesg");
    collect_block_evidence(&mut response);
    collect_network_evidence(&mut response);
    collect_bus_evidence(&mut response, "pci", "/sys/bus/pci/devices");
    collect_bus_evidence(&mut response, "usb", "/sys/bus/usb/devices");
    collect_graphics_evidence(&mut response);
    collect_directory_evidence(&mut response, "devices.dri", "/dev/dri");
    add_evidence(
        &mut response,
        "devices.fb0",
        if Path::new("/dev/fb0").exists() {
            "present"
        } else {
            "absent"
        },
        "ok",
    );
    response
}

#[cfg(target_os = "linux")]
fn collect_file_evidence(response: &mut EvidenceResponse, key: &str, path: &str) {
    match fs::read_to_string(path) {
        Ok(value) => add_evidence(response, key, value, "ok"),
        Err(error) => add_evidence(response, key, error.to_string(), "unavailable"),
    }
}

#[cfg(target_os = "linux")]
fn collect_command_evidence(response: &mut EvidenceResponse, key: &str, command: &str) {
    match ProcessCommand::new(command).output() {
        Ok(output) => {
            let mut value = String::from_utf8_lossy(&output.stdout).into_owned();
            if !output.stderr.is_empty() {
                value.push_str("\n[stderr]\n");
                value.push_str(&String::from_utf8_lossy(&output.stderr));
            }
            add_evidence(
                response,
                key,
                value,
                if output.status.success() {
                    "ok"
                } else {
                    "command-failed"
                },
            );
        }
        Err(error) => add_evidence(response, key, error.to_string(), "unavailable"),
    }
}

#[cfg(target_os = "linux")]
fn collect_directory_evidence(response: &mut EvidenceResponse, key: &str, path: &str) {
    let mut names = Vec::new();
    match fs::read_dir(path) {
        Ok(entries) => {
            for entry in entries.flatten() {
                if let Some(name) = entry.file_name().to_str() {
                    names.push(name.to_owned());
                }
            }
            names.sort_unstable();
            add_evidence(response, key, names.join("\n"), "ok");
        }
        Err(error) => add_evidence(response, key, error.to_string(), "unavailable"),
    }
}

#[cfg(target_os = "linux")]
fn sysfs_value(path: &Path) -> Option<String> {
    fs::read_to_string(path)
        .ok()
        .map(|value| value.trim().to_owned())
}

#[cfg(target_os = "linux")]
fn sysfs_link(path: &Path) -> Option<String> {
    fs::read_link(path).ok().and_then(|value| {
        value
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
    })
}

#[cfg(target_os = "linux")]
fn collect_block_evidence(response: &mut EvidenceResponse) {
    let Ok(entries) = fs::read_dir("/sys/class/block") else {
        add_evidence(
            response,
            "storage.block-devices",
            "cannot read /sys/class/block",
            "unavailable",
        );
        return;
    };
    let mut names = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        names.push(name.clone());
        let path = entry.path();
        let details = [
            format!(
                "size={}",
                sysfs_value(&path.join("size")).unwrap_or_default()
            ),
            format!(
                "removable={}",
                sysfs_value(&path.join("removable")).unwrap_or_default()
            ),
            format!("ro={}", sysfs_value(&path.join("ro")).unwrap_or_default()),
            format!("partition={}", path.join("partition").exists()),
            format!(
                "driver={}",
                sysfs_link(&path.join("device/driver")).unwrap_or_else(|| "unbound".to_owned())
            ),
        ];
        add_evidence(
            response,
            &format!("storage.block.{name}"),
            details.join(" "),
            "ok",
        );
    }
    names.sort_unstable();
    add_evidence(response, "storage.block-devices", names.join("\n"), "ok");
}

#[cfg(target_os = "linux")]
fn collect_network_evidence(response: &mut EvidenceResponse) {
    let Ok(entries) = fs::read_dir("/sys/class/net") else {
        add_evidence(
            response,
            "network.interfaces",
            "cannot read /sys/class/net",
            "unavailable",
        );
        return;
    };
    let mut names = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        names.push(name.clone());
        let path = entry.path();
        let details = [
            format!(
                "operstate={}",
                sysfs_value(&path.join("operstate")).unwrap_or_default()
            ),
            format!(
                "carrier={}",
                sysfs_value(&path.join("carrier")).unwrap_or_default()
            ),
            format!(
                "address={}",
                sysfs_value(&path.join("address")).unwrap_or_default()
            ),
            format!(
                "driver={}",
                sysfs_link(&path.join("device/driver")).unwrap_or_else(|| "unbound".to_owned())
            ),
        ];
        add_evidence(
            response,
            &format!("network.interface.{name}"),
            details.join(" "),
            "ok",
        );
    }
    names.sort_unstable();
    add_evidence(response, "network.interfaces", names.join("\n"), "ok");
}

#[cfg(target_os = "linux")]
fn collect_bus_evidence(response: &mut EvidenceResponse, bus: &str, path: &str) {
    let Ok(entries) = fs::read_dir(path) else {
        add_evidence(
            response,
            &format!("{bus}.devices"),
            format!("cannot read {path}"),
            "unavailable",
        );
        return;
    };
    let mut names = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        names.push(name.clone());
        let device_path = entry.path();
        let driver = sysfs_link(&device_path.join("driver"));
        let details = [
            format!(
                "vendor={}",
                sysfs_value(&device_path.join("vendor")).unwrap_or_default()
            ),
            format!(
                "device={}",
                sysfs_value(&device_path.join("device")).unwrap_or_default()
            ),
            format!(
                "class={}",
                sysfs_value(&device_path.join("class")).unwrap_or_default()
            ),
            format!(
                "modalias={}",
                sysfs_value(&device_path.join("modalias")).unwrap_or_default()
            ),
            format!(
                "driver={}",
                driver.clone().unwrap_or_else(|| "unbound".to_owned())
            ),
        ];
        add_evidence(
            response,
            &format!("{bus}.device.{name}"),
            details.join(" "),
            if driver.is_some() { "ok" } else { "unbound" },
        );
    }
    names.sort_unstable();
    add_evidence(response, &format!("{bus}.devices"), names.join("\n"), "ok");
}

#[cfg(target_os = "linux")]
fn collect_graphics_evidence(response: &mut EvidenceResponse) {
    let Ok(entries) = fs::read_dir("/sys/class/drm") else {
        add_evidence(
            response,
            "graphics.drm",
            "cannot read /sys/class/drm",
            "unavailable",
        );
        return;
    };
    let mut names = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let path = entry.path();
        let status = sysfs_value(&path.join("status"));
        let modes = sysfs_value(&path.join("modes"));
        if status.is_some() || modes.is_some() {
            names.push(name.clone());
            add_evidence(
                response,
                &format!("graphics.drm.{name}"),
                format!(
                    "status={} modes={}",
                    status.unwrap_or_else(|| "unknown".to_owned()),
                    modes.unwrap_or_else(|| "none".to_owned())
                ),
                "ok",
            );
        }
    }
    names.sort_unstable();
    add_evidence(response, "graphics.drm", names.join("\n"), "ok");
}

async fn write_boot_image<S>(
    stream: &mut h3::server::RequestStream<S, Bytes>,
    instruction: &BootImageInstruction,
) -> Result<(), Box<dyn Error + Send + Sync>>
where
    S: h3::quic::BidiStream<Bytes>,
{
    let target = validate_boot_target(instruction)?;
    let mut target_file = tokio_fs::OpenOptions::new()
        .write(true)
        .open(target)
        .await?;
    let mut digest = Sha256::new();
    let mut received = 0u64;

    println!(
        "PORTAL_BOOT_IMAGE_WRITE=begin target={} bytes={} sha256={}",
        instruction.target(),
        instruction.image_bytes(),
        instruction.image_sha256()
    );
    while let Some(chunk) = stream.recv_data().await? {
        let bytes = chunk.chunk();
        received = received
            .checked_add(bytes.len() as u64)
            .ok_or("boot-image byte count overflowed")?;
        if received > instruction.image_bytes() {
            return Err("boot-image stream exceeded its declared length".into());
        }
        digest.update(bytes);
        target_file.write_all(bytes).await?;
    }
    if received != instruction.image_bytes() {
        return Err(format!(
            "boot-image stream ended at {received} bytes; expected {}",
            instruction.image_bytes()
        )
        .into());
    }
    target_file.flush().await?;
    target_file.sync_all().await?;
    let actual_digest = hex_digest(&digest.finalize());
    if actual_digest != instruction.image_sha256() {
        return Err(format!(
            "boot-image digest mismatch: received {actual_digest}, expected {}",
            instruction.image_sha256()
        )
        .into());
    }
    Ok(())
}

fn validate_boot_target(
    instruction: &BootImageInstruction,
) -> Result<PathBuf, Box<dyn Error + Send + Sync>> {
    let target = PathBuf::from(instruction.target());

    #[cfg(target_os = "linux")]
    {
        let name = target
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or("boot-image target has no device name")?;
        let sysfs = Path::new("/sys/class/block").join(name);
        if !sysfs.is_dir() {
            return Err(format!("boot-image target is not a block device: {target:?}").into());
        }
        if sysfs.join("partition").exists() {
            return Err(format!("boot-image target must be a whole disk: {target:?}").into());
        }
        let removable = fs::read_to_string(sysfs.join("removable"))?;
        if removable.trim() != "0" {
            return Err(format!("refusing removable boot-image target: {target:?}").into());
        }
        if fs::read_dir(sysfs.join("holders"))?.next().is_some() {
            return Err(format!("boot-image target has active holders: {target:?}").into());
        }
        let target_prefix = format!("/dev/{name}");
        let mounted = fs::read_to_string("/proc/mounts")?.lines().any(|line| {
            let Some(source) = line.split_whitespace().next() else {
                return false;
            };
            if source == target_prefix {
                return true;
            }
            source.strip_prefix(&target_prefix).is_some_and(|suffix| {
                !suffix.is_empty() && suffix.chars().all(|c| c == 'p' || c.is_ascii_digit())
            })
        });
        if mounted {
            return Err(format!("boot-image target has mounted children: {target:?}").into());
        }
        let sectors: u64 = fs::read_to_string(sysfs.join("size"))?.trim().parse()?;
        let capacity = sectors
            .checked_mul(512)
            .ok_or("boot-image target capacity overflowed")?;
        if capacity < instruction.image_bytes() {
            return Err(format!(
                "boot-image target has {capacity} bytes; image needs {}",
                instruction.image_bytes()
            )
            .into());
        }
    }

    #[cfg(not(target_os = "linux"))]
    {
        let metadata = fs::metadata(&target)?;
        if !metadata.is_file() || metadata.len() < instruction.image_bytes() {
            return Err(format!("boot-image test target is too small: {target:?}").into());
        }
    }

    Ok(target)
}

async fn handle_time_request<C>(
    resolver: h3::server::RequestResolver<C, Bytes>,
    channel: &PortalChannel,
    session_nonce: &[u8],
) -> Result<(i64, i64), Box<dyn Error + Send + Sync>>
where
    C: h3::quic::Connection<Bytes>,
    C::BidiStream: h3::quic::BidiStream<Bytes>,
{
    let (request, mut stream) = resolver.resolve_request().await?;
    if request.uri().path() != "/portal.v1.Portal/Time" {
        return Err("first tunnel request must negotiate time".into());
    }
    let provided_proof = request
        .headers()
        .get(SESSION_PROOF_HEADER)
        .ok_or("missing operator session proof")?
        .to_str()?;
    if provided_proof != channel.session_proof_hex(session_nonce, "operator") {
        return Err("operator time proof was invalid".into());
    }
    let endpoint_received = unix_millis()?;
    let endpoint_sent = unix_millis()?;
    let response = Response::builder()
        .status(StatusCode::OK)
        .header(TIME_ENDPOINT_RECEIVED_HEADER, endpoint_received.to_string())
        .header(TIME_ENDPOINT_SENT_HEADER, endpoint_sent.to_string())
        .header(
            SESSION_PROOF_HEADER,
            channel.session_proof_hex(session_nonce, "endpoint"),
        )
        .body(())?;
    stream.send_response(response).await?;
    finish_server_stream(&mut stream).await?;
    Ok((endpoint_received, endpoint_sent))
}

async fn handle_time_confirmation<C>(
    resolver: h3::server::RequestResolver<C, Bytes>,
    channel: &PortalChannel,
    session_nonce: &[u8],
    endpoint_received: i64,
    endpoint_sent: i64,
) -> Result<WakeTimeAgreement, Box<dyn Error + Send + Sync>>
where
    C: h3::quic::Connection<Bytes>,
    C::BidiStream: h3::quic::BidiStream<Bytes>,
{
    let (request, mut stream) = resolver.resolve_request().await?;
    if request.uri().path() != TIME_CONFIRM_PATH {
        return Err("second tunnel request must confirm time".into());
    }
    let provided_proof = request
        .headers()
        .get(SESSION_PROOF_HEADER)
        .ok_or("missing operator time confirmation proof")?
        .to_str()?;
    if provided_proof != channel.session_proof_hex(session_nonce, "operator") {
        return Err("operator time confirmation proof was invalid".into());
    }
    let operator_sent = header_i64(request.headers(), TIME_OPERATOR_SENT_HEADER)?;
    let provided_endpoint_received = header_i64(request.headers(), TIME_ENDPOINT_RECEIVED_HEADER)?;
    let provided_endpoint_sent = header_i64(request.headers(), TIME_ENDPOINT_SENT_HEADER)?;
    let operator_received = header_i64(request.headers(), TIME_OPERATOR_RECEIVED_HEADER)?;
    if provided_endpoint_received != endpoint_received || provided_endpoint_sent != endpoint_sent {
        return Err("operator time confirmation did not match the time response".into());
    }
    let agreement = WakeTimeAgreement::negotiate(
        session_nonce,
        operator_sent,
        endpoint_received,
        endpoint_sent,
        operator_received,
        TIME_CLOCK_UNCERTAINTY_MILLIS,
        TIME_AGREEMENT_LIFETIME_MILLIS,
    )?;
    let response = Response::builder().status(StatusCode::OK).body(())?;
    stream.send_response(response).await?;
    finish_server_stream(&mut stream).await?;
    Ok(agreement)
}

async fn finish_server_stream<S>(
    stream: &mut h3::server::RequestStream<S, Bytes>,
) -> Result<(), StreamError>
where
    S: h3::quic::BidiStream<Bytes>,
{
    match stream.finish().await {
        Ok(()) => Ok(()),
        Err(StreamError::RemoteTerminate { code, .. })
            if code == h3::error::Code::H3_NO_ERROR || code.value() == 0 =>
        {
            Ok(())
        }
        Err(error) => Err(error),
    }
}

async fn run_operator(
    board_certificate: Option<&Path>,
    composition_path: &Path,
    boot_image: Option<&Path>,
    target_device: Option<&str>,
    evidence_output: Option<&Path>,
    screenshot_output: Option<&Path>,
) -> Result<(), Box<dyn Error + Send + Sync>> {
    let composition = verify_composition(composition_path)?;
    let channel = composition.channel.channel(
        &composition.portal_entropy_hex,
        composition.policy.confirmations,
    )?;
    let prepared_boot_image = match boot_image {
        Some(path) => Some(prepare_boot_image(path).await?),
        None => None,
    };
    let board = BoardConfig::from_manifest(&composition.board, board_certificate)?;
    let portal = Portal::new();
    let mut provider = BoardRendezvousProvider::from_config(&board, channel.clone())?;
    println!("operator waiting for board rendezvous; press Ctrl-C to cancel");
    let rendezvous = tokio::select! {
        rendezvous = provider.resolve() => rendezvous?,
        signal = tokio::signal::ctrl_c() => {
            signal?;
            return Err("operator cancelled while waiting for board rendezvous".into());
        }
    };
    println!("PORTAL_BOARD_POLICY_SOURCE=verified-manifest");
    println!(
        "PORTAL_BOARD_REPLICATION=full-packet-replication-v1 quorum={}",
        composition.policy.redundancy.quorum
    );
    let connect: SocketAddr = rendezvous.address().parse()?;
    println!(
        "operator rendezvous candidate: {} server_name={} connect={}",
        rendezvous.address(),
        rendezvous.server_name(),
        connect
    );
    let session = BoardMovement::new()
        .negotiate(rendezvous.clone())
        .begin_tunnel()
        .bind(AdminProfile::new()?);
    let client_config = client_config(&rendezvous)?;
    let local_bind = if connect.is_ipv4() {
        SocketAddr::from(([0, 0, 0, 0], 0))
    } else {
        SocketAddr::from(([0; 8], 0))
    };
    println!("operator local bind: {local_bind}");
    let mut endpoint = quinn::Endpoint::client(local_bind)?;
    endpoint.set_default_client_config(client_config);

    let connecting = endpoint.connect(connect, rendezvous.server_name())?;
    let connection = connecting.await.map_err(|error| {
        format!(
            "operator direct tunnel connect to {} (server_name={}) failed: {error:?}",
            connect,
            rendezvous.server_name()
        )
    })?;
    println!("portal operator phase: {:?}", portal.phase());
    println!("operator protocol: {}", session.hint().identifier());
    println!("operator rendezvous: {}", session.rendezvous().address());
    println!("operator connected to {}", connection.remote_address());
    let h3_connection = h3_quinn::Connection::new(connection);
    let (mut driver, mut send_request) = h3::client::new(h3_connection).await?;

    let drive = async move {
        Err::<(), ConnectionError>(std::future::poll_fn(|context| driver.poll_close(context)).await)
    };
    let request = async move {
        let operator_sent = unix_millis()?;
        let time_request = Request::builder()
            .method("POST")
            .uri(TIME_PATH)
            .header(
                SESSION_PROOF_HEADER,
                channel.session_proof_hex(rendezvous.session_nonce(), "operator"),
            )
            .header(TIME_OPERATOR_SENT_HEADER, operator_sent.to_string())
            .body(())?;
        let mut time_stream = send_request.send_request(time_request).await?;
        time_stream.finish().await?;
        let time_response = time_stream.recv_response().await?;
        if time_response.status() != StatusCode::OK {
            return Err(format!(
                "unexpected time response status: {}",
                time_response.status()
            )
            .into());
        }
        let endpoint_received = header_i64(time_response.headers(), TIME_ENDPOINT_RECEIVED_HEADER)?;
        let endpoint_sent = header_i64(time_response.headers(), TIME_ENDPOINT_SENT_HEADER)?;
        let endpoint_proof = header_text(time_response.headers(), SESSION_PROOF_HEADER)?;
        if endpoint_proof != channel.session_proof_hex(rendezvous.session_nonce(), "endpoint") {
            return Err("endpoint time proof was invalid".into());
        }
        let operator_received = unix_millis()?;
        let agreement = WakeTimeAgreement::negotiate(
            rendezvous.session_nonce(),
            operator_sent,
            endpoint_received,
            endpoint_sent,
            operator_received,
            TIME_CLOCK_UNCERTAINTY_MILLIS,
            TIME_AGREEMENT_LIFETIME_MILLIS,
        )?;
        let confirmation_request = Request::builder()
            .method("POST")
            .uri(TIME_CONFIRM_URI)
            .header(
                SESSION_PROOF_HEADER,
                channel.session_proof_hex(rendezvous.session_nonce(), "operator"),
            )
            .header(TIME_OPERATOR_SENT_HEADER, operator_sent.to_string())
            .header(TIME_ENDPOINT_RECEIVED_HEADER, endpoint_received.to_string())
            .header(TIME_ENDPOINT_SENT_HEADER, endpoint_sent.to_string())
            .header(TIME_OPERATOR_RECEIVED_HEADER, operator_received.to_string())
            .body(())?;
        let mut confirmation_stream = send_request.send_request(confirmation_request).await?;
        confirmation_stream.finish().await?;
        let confirmation_response = confirmation_stream.recv_response().await?;
        if confirmation_response.status() != StatusCode::OK {
            return Err(format!(
                "unexpected time confirmation status: {}",
                confirmation_response.status()
            )
            .into());
        }
        println!("PORTAL_TIME_AGREEMENT=established");
        let action_window = agreement.action_window()?;
        let action_id = if prepared_boot_image.is_some() {
            BOOT_IMAGE_ACTION_ID
        } else if evidence_output.is_some() {
            EVIDENCE_ACTION_ID
        } else if screenshot_output.is_some() {
            FRAME_ACTION_ID
        } else {
            "portal.ping"
        };
        let action = ActionValidity::new(
            action_id,
            1,
            rendezvous.session_nonce(),
            action_window.earliest_millis(),
            agreement.valid_until_shared_millis(),
        )?;
        agreement.accepts_action(&action, ClockRole::Operator, unix_millis()?)?;

        if let Some(image) = &prepared_boot_image {
            let target_device = target_device.ok_or("boot-image target is required")?;
            let instruction =
                BootImageInstruction::new(target_device, image.bytes, image.sha256.clone())
                    .map_err(|error| format!("invalid boot-image instruction: {error:?}"))?;
            println!(
                "PORTAL_BOOT_IMAGE=prepared path={} bytes={} sha256={}",
                image.path.display(),
                instruction.image_bytes(),
                instruction.image_sha256()
            );

            let request = Request::builder()
                .method("POST")
                .uri(BOOT_IMAGE_URI)
                .header(CONTENT_TYPE, "application/octet-stream")
                .header(
                    SESSION_PROOF_HEADER,
                    channel.session_proof_hex(rendezvous.session_nonce(), "operator"),
                )
                .header(ACTION_ID_HEADER, action.action_id())
                .header(ACTION_SEQUENCE_HEADER, action.sequence().to_string())
                .header(
                    ACTION_NOT_BEFORE_HEADER,
                    action.not_before_millis().to_string(),
                )
                .header(
                    ACTION_EXPIRES_HEADER,
                    action.expires_at_millis().to_string(),
                )
                .header(BOOT_IMAGE_TARGET_HEADER, instruction.target())
                .header(
                    BOOT_IMAGE_BYTES_HEADER,
                    instruction.image_bytes().to_string(),
                )
                .header(BOOT_IMAGE_SHA256_HEADER, instruction.image_sha256())
                .body(())?;
            let mut stream = send_request.send_request(request).await?;
            let mut image_file = tokio_fs::File::open(&image.path).await?;
            let mut buffer = vec![0u8; 1024 * 1024];
            loop {
                let read = image_file.read(&mut buffer).await?;
                if read == 0 {
                    break;
                }
                stream
                    .send_data(Bytes::copy_from_slice(&buffer[..read]))
                    .await?;
            }
            stream.finish().await?;

            let response = stream.recv_response().await?;
            if response.status() != StatusCode::OK {
                return Err(format!("unexpected boot-image status: {}", response.status()).into());
            }
            let endpoint_proof = header_text(response.headers(), SESSION_PROOF_HEADER)?;
            if endpoint_proof != channel.session_proof_hex(rendezvous.session_nonce(), "endpoint") {
                return Err("endpoint boot-image proof was invalid".into());
            }
            if header_text(response.headers(), BOOT_IMAGE_RESULT_HEADER)? != "written" {
                return Err("endpoint did not report a completed boot-image write".into());
            }
            if header_u64(response.headers(), BOOT_IMAGE_BYTES_HEADER)? != instruction.image_bytes()
            {
                return Err("endpoint reported a different boot-image length".into());
            }
            if header_text(response.headers(), BOOT_IMAGE_SHA256_HEADER)?
                != instruction.image_sha256()
            {
                return Err("endpoint reported a different boot-image digest".into());
            }
            let _ = collect_client_body(&mut stream).await?;
            println!(
                "PORTAL_BOOT_IMAGE=written target={} bytes={} sha256={}",
                instruction.target(),
                instruction.image_bytes(),
                instruction.image_sha256()
            );
        } else if let Some(output_path) = evidence_output {
            let request = Request::builder()
                .method("POST")
                .uri(EVIDENCE_URI)
                .header(CONTENT_TYPE, "application/grpc")
                .header(
                    SESSION_PROOF_HEADER,
                    channel.session_proof_hex(rendezvous.session_nonce(), "operator"),
                )
                .header(ACTION_ID_HEADER, action.action_id())
                .header(ACTION_SEQUENCE_HEADER, action.sequence().to_string())
                .header(
                    ACTION_NOT_BEFORE_HEADER,
                    action.not_before_millis().to_string(),
                )
                .header(
                    ACTION_EXPIRES_HEADER,
                    action.expires_at_millis().to_string(),
                )
                .body(())?;
            let mut stream = send_request.send_request(request).await?;
            stream.finish().await?;

            let response = stream.recv_response().await?;
            if response.status() != StatusCode::OK {
                return Err(format!("unexpected evidence status: {}", response.status()).into());
            }
            let endpoint_proof = header_text(response.headers(), SESSION_PROOF_HEADER)?;
            if endpoint_proof != channel.session_proof_hex(rendezvous.session_nonce(), "endpoint") {
                return Err("endpoint evidence proof was invalid".into());
            }
            let response_body = collect_client_body(&mut stream).await?;
            let evidence = EvidenceResponse::decode_grpc_frame(&response_body)
                .map_err(|error| format!("invalid evidence response: {error:?}"))?;
            let trailers = stream
                .recv_trailers()
                .await?
                .ok_or("missing evidence gRPC trailers")?;
            if trailers.get("grpc-status") != Some(&HeaderValue::from_static("0")) {
                return Err("evidence gRPC status was not successful".into());
            }
            write_evidence_report(output_path, &evidence).await?;
            println!(
                "PORTAL_EVIDENCE=written path={} platform={} entries={}",
                output_path.display(),
                evidence.platform(),
                evidence.entries().len()
            );
        } else if let Some(output_path) = screenshot_output {
            let request = Request::builder()
                .method("POST")
                .uri(FRAME_URI)
                .header(CONTENT_TYPE, "application/grpc")
                .header(
                    SESSION_PROOF_HEADER,
                    channel.session_proof_hex(rendezvous.session_nonce(), "operator"),
                )
                .header(ACTION_ID_HEADER, action.action_id())
                .header(ACTION_SEQUENCE_HEADER, action.sequence().to_string())
                .header(
                    ACTION_NOT_BEFORE_HEADER,
                    action.not_before_millis().to_string(),
                )
                .header(
                    ACTION_EXPIRES_HEADER,
                    action.expires_at_millis().to_string(),
                )
                .body(())?;
            let mut stream = send_request.send_request(request).await?;
            stream.finish().await?;

            let response = stream.recv_response().await?;
            if response.status() != StatusCode::OK {
                return Err(format!("unexpected frame status: {}", response.status()).into());
            }
            let endpoint_proof = header_text(response.headers(), SESSION_PROOF_HEADER)?;
            if endpoint_proof != channel.session_proof_hex(rendezvous.session_nonce(), "endpoint") {
                return Err("endpoint frame proof was invalid".into());
            }
            let response_body = collect_client_body(&mut stream).await?;
            let frame = FrameResponse::decode_grpc_frame(&response_body)
                .map_err(|error| format!("invalid frame response: {error:?}"))?;
            let trailers = stream
                .recv_trailers()
                .await?
                .ok_or("missing frame gRPC trailers")?;
            if trailers.get("grpc-status") != Some(&HeaderValue::from_static("0")) {
                return Err("frame gRPC status was not successful".into());
            }
            if frame.status() != "ok" {
                return Err(format!("frame capture unavailable: {}", frame.message()).into());
            }
            if frame.format() != "image/x-portable-pixmap" || frame.image().is_empty() {
                return Err("endpoint returned an invalid frame image".into());
            }
            write_frame_report(output_path, &frame).await?;
            println!(
                "PORTAL_FRAME=written path={} width={} height={} bytes={}",
                output_path.display(),
                frame.width(),
                frame.height(),
                frame.image().len()
            );
        } else {
            let request = Request::builder()
                .method("POST")
                .uri(SERVICE_PATH)
                .header(CONTENT_TYPE, "application/grpc")
                .header(
                    SESSION_PROOF_HEADER,
                    channel.session_proof_hex(rendezvous.session_nonce(), "operator"),
                )
                .header(ACTION_ID_HEADER, action.action_id())
                .header(ACTION_SEQUENCE_HEADER, action.sequence().to_string())
                .header(
                    ACTION_NOT_BEFORE_HEADER,
                    action.not_before_millis().to_string(),
                )
                .header(
                    ACTION_EXPIRES_HEADER,
                    action.expires_at_millis().to_string(),
                )
                .body(())?;
            let mut stream = send_request.send_request(request).await?;
            let request_message = PingRequest::new("hello from operator");
            stream
                .send_data(Bytes::from(request_message.encode_grpc_frame()))
                .await?;
            stream.finish().await?;

            let response = stream.recv_response().await?;
            if response.status() != StatusCode::OK {
                return Err(format!("unexpected HTTP/3 status: {}", response.status()).into());
            }
            let endpoint_proof = response
                .headers()
                .get(SESSION_PROOF_HEADER)
                .ok_or("missing endpoint session proof")?
                .to_str()?;
            if endpoint_proof != channel.session_proof_hex(rendezvous.session_nonce(), "endpoint") {
                return Err("endpoint session proof was invalid".into());
            }
            let response_body = collect_client_body(&mut stream).await?;
            let response_message = PingResponse::decode_grpc_frame(&response_body)
                .map_err(|error| format!("invalid Ping response: {error:?}"))?;
            let trailers = stream
                .recv_trailers()
                .await?
                .ok_or("missing gRPC trailers")?;
            if trailers.get("grpc-status") != Some(&HeaderValue::from_static("0")) {
                return Err("gRPC status was not successful".into());
            }
            println!("operator received: {}", response_message.message());
        }
        Ok::<(), Box<dyn Error + Send + Sync>>(())
    };

    let (request_result, drive_result) = tokio::join!(request, drive);
    request_result?;
    match drive_result {
        Ok(()) => {}
        Err(error) if error.is_h3_no_error() => {}
        Err(error) => return Err(error.into()),
    }
    endpoint.wait_idle().await;
    Ok(())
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
