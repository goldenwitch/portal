#![forbid(unsafe_code)]

use std::{
    error::Error,
    fs,
    io::Write,
    net::SocketAddr,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use bytes::{Buf, Bytes};
use h3::error::{ConnectionError, StreamError};
use h3_quinn::quinn::{self, crypto::rustls::QuicServerConfig};
use http::{
    header::{HeaderMap, HeaderValue, CONTENT_TYPE},
    Request, Response, StatusCode,
};
use portal::{
    ActionValidity, BoardMovement, ClockRole, Portal, PortalChannel, RendezvousContext,
    RendezvousProvider, WakeTimeAgreement,
};
use portal_compose::verify_composition;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};

mod board;
mod protocol;
mod rendezvous;

pub use board::{
    observed_network_restrictions, probe_board_reads, probe_board_roundtrip, BoardAddressAttempt,
    BoardAddressFamily, BoardAddressOutcome, BoardConfig, BoardNetworkRestriction,
    BoardNodeIdentity, BoardReadObservation, BoardReadState, BoardRoundtripObservation,
};
use board::{run_board, BoardRendezvousProvider};
use protocol::{PingProfile, PingRequest, PingResponse};
use rendezvous::LoopbackRendezvous;

const ALPN: &[u8] = b"h3";
const DEFAULT_LISTEN: &str = "127.0.0.1:4545";
const DEFAULT_CERT_PATH: &str = "target/portal-desktop/server.der";
const DEFAULT_BOARD_LISTEN: &str = "127.0.0.1:4646";
const DEFAULT_BOARD_CERT_PATH: &str = "target/portal-desktop/board.der";
const DEFAULT_COMPOSITION_PATH: &str = "target/portal/composition";
const SERVICE_PATH: &str = "https://localhost/portal.v1.Portal/Ping";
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
const TIME_CLOCK_UNCERTAINTY_MILLIS: u64 = 250;
const TIME_AGREEMENT_LIFETIME_MILLIS: u64 = 30_000;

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
        board: Option<BoardConfig>,
        composition: PathBuf,
    },
    Operator {
        connect: SocketAddr,
        cert_path: PathBuf,
        board: Option<BoardConfig>,
        composition: PathBuf,
    },
}

pub fn parse_command() -> Result<Command, Box<dyn Error + Send + Sync>> {
    let mut args = std::env::args().skip(1);
    let role = args
        .next()
        .ok_or("role is required: endpoint or operator")?;

    if role == "board" {
        let address = args
            .next()
            .unwrap_or_else(|| DEFAULT_BOARD_LISTEN.to_owned())
            .parse()?;
        let cert_path = PathBuf::from(
            args.next()
                .unwrap_or_else(|| DEFAULT_BOARD_CERT_PATH.to_owned()),
        );
        if args.next().is_some() {
            return Err("usage: portal-desktop board [address] [certificate]".into());
        }
        return Ok(Command::Board {
            listen: address,
            cert_path,
        });
    }

    if role == "probe" {
        let host = args.next().ok_or("probe needs a public board host")?;
        if args.next().is_some() {
            return Err("usage: portal-desktop probe <public-board-host>".into());
        }
        return Ok(Command::Probe {
            board: BoardConfig::from_public_host(host)?,
        });
    }

    if role == "probe-roundtrip" {
        let host = args
            .next()
            .ok_or("probe-roundtrip needs a synthetic board host")?;
        if args.next().is_some() {
            return Err("usage: portal-desktop probe-roundtrip <synthetic-board-host>".into());
        }
        return Ok(Command::ProbeRoundtrip {
            board: BoardConfig::from_public_host(host)?,
        });
    }

    if role == "watch" {
        let host = args.next().ok_or("watch needs a public board host")?;
        let seconds = args
            .next()
            .map(|value| value.parse())
            .transpose()?
            .unwrap_or(60);
        let require_churn =
            match args.next() {
                Some(flag) if flag == "--require-churn" => true,
                Some(_) => return Err(
                    "usage: portal-desktop watch <public-board-host> [seconds] [--require-churn]"
                        .into(),
                ),
                None => false,
            };
        return Ok(Command::ProbeWatch {
            board: BoardConfig::from_public_host(host)?,
            seconds,
            require_churn,
        });
    }

    let address = args
        .next()
        .unwrap_or_else(|| DEFAULT_LISTEN.to_owned())
        .parse()?;
    let cert_path = PathBuf::from(args.next().unwrap_or_else(|| DEFAULT_CERT_PATH.to_owned()));
    let mut board = None;
    let mut composition = PathBuf::from(DEFAULT_COMPOSITION_PATH);
    if let Some(first) = args.next() {
        if first == "--composition" {
            composition = PathBuf::from(args.next().ok_or("--composition needs a path")?);
        } else {
            let board_address = first.parse()?;
            let board_certificate = args
                .next()
                .unwrap_or_else(|| DEFAULT_BOARD_CERT_PATH.to_owned());
            board = Some(BoardConfig::new(board_address, board_certificate));
            if let Some(flag) = args.next() {
                if flag != "--composition" {
                    return Err("expected --composition after board arguments".into());
                }
                composition = PathBuf::from(args.next().ok_or("--composition needs a path")?);
            }
        }
    }

    if args.next().is_some() {
        return Err("usage: portal-desktop <endpoint|operator> [address] [certificate] [board-address] [board-certificate] [--composition path]".into());
    }

    match role.as_str() {
        "endpoint" => Ok(Command::Endpoint {
            listen: address,
            cert_path,
            board,
            composition,
        }),
        "operator" => Ok(Command::Operator {
            connect: address,
            cert_path,
            board,
            composition,
        }),
        _ => Err("role must be endpoint or operator".into()),
    }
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
            board,
            composition,
        } => run_endpoint(listen, listen, &cert_path, board, &composition).await,
        Command::Operator {
            connect,
            cert_path,
            board,
            composition,
        } => run_operator(connect, &cert_path, board, &composition).await,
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
    board: Option<BoardConfig>,
    composition_path: &Path,
) -> Result<(), Box<dyn Error + Send + Sync>> {
    run_rescue_endpoint_with_address(listen, listen, cert_path, board, composition_path).await
}

pub async fn run_rescue_endpoint_with_address(
    listen: SocketAddr,
    rendezvous_address: SocketAddr,
    cert_path: &Path,
    board: Option<BoardConfig>,
    composition_path: &Path,
) -> Result<(), Box<dyn Error + Send + Sync>> {
    run_endpoint(
        listen,
        rendezvous_address,
        cert_path,
        board,
        composition_path,
    )
    .await
}

async fn run_endpoint(
    listen: SocketAddr,
    rendezvous_address: SocketAddr,
    cert_path: &Path,
    board: Option<BoardConfig>,
    composition_path: &Path,
) -> Result<(), Box<dyn Error + Send + Sync>> {
    let composition = verify_composition(composition_path)?;
    let channel = composition
        .channel
        .channel(&composition.portal_entropy_hex)?;
    let board = match board {
        Some(config) => Some(config.with_manifest(&composition.board)?),
        None if composition_path.exists() => Some(BoardConfig::from_manifest(&composition.board)?),
        None => None,
    };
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
    let mut publish_handle = if let Some(board) = board {
        let mut provider = BoardRendezvousProvider::from_config(&board, channel.clone())?;
        let announcement = rendezvous.clone();
        Some(tokio::spawn(async move {
            provider.publish_forever(&announcement).await
        }))
    } else {
        None
    };
    let session = BoardMovement::new()
        .negotiate(rendezvous)
        .begin_tunnel()
        .bind(PingProfile::new()?);
    println!("portal endpoint phase: {:?}", portal.phase());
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
        match tokio::time::timeout(
            Duration::from_secs(30),
            handle_endpoint_connection(connection, &channel, &session_nonce),
        )
        .await
        {
            Ok(Ok(())) => break Ok(()),
            Ok(Err(error)) => {
                eprintln!("endpoint connection failed: {error}");
                println!("PORTAL_ENDPOINT_RETRY=1");
            }
            Err(_) => {
                eprintln!("endpoint connection timed out after 30 seconds");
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
    tokio::time::sleep(Duration::from_millis(250)).await;
    println!("PORTAL_RESPONSE_FLUSH=complete");
    Ok(())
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
    Ok(())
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
    connect: SocketAddr,
    cert_path: &Path,
    board: Option<BoardConfig>,
    composition_path: &Path,
) -> Result<(), Box<dyn Error + Send + Sync>> {
    let composition = verify_composition(composition_path)?;
    let channel = composition
        .channel
        .channel(&composition.portal_entropy_hex)?;
    let board = match board {
        Some(config) => Some(config.with_manifest(&composition.board)?),
        None if composition_path.exists() => Some(BoardConfig::from_manifest(&composition.board)?),
        None => None,
    };
    let board_backed = board.is_some();
    let portal = Portal::new();
    let rendezvous = match board {
        Some(board) => {
            let mut provider = BoardRendezvousProvider::from_config(&board, channel.clone())?;
            println!("operator waiting for board rendezvous; press Ctrl-C to cancel");
            tokio::select! {
                rendezvous = provider.resolve() => rendezvous?,
                signal = tokio::signal::ctrl_c() => {
                    signal?;
                    return Err("operator cancelled while waiting for board rendezvous".into());
                }
            }
        }
        None => LoopbackRendezvous::new(connect, cert_path).resolve()?,
    };
    let connect = if board_backed {
        rendezvous.address().parse()?
    } else {
        connect
    };
    println!(
        "operator rendezvous candidate: {} server_name={} connect={}",
        rendezvous.address(),
        rendezvous.server_name(),
        connect
    );
    let session = BoardMovement::new()
        .negotiate(rendezvous.clone())
        .begin_tunnel()
        .bind(PingProfile::new()?);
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
        let action = ActionValidity::new(
            "portal.ping",
            1,
            rendezvous.session_nonce(),
            action_window.earliest_millis(),
            agreement.valid_until_shared_millis(),
        )?;
        agreement.accepts_action(&action, ClockRole::Operator, unix_millis()?)?;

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
