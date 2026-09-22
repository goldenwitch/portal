use std::{
    collections::BTreeMap,
    net::UdpSocket,
    path::PathBuf,
    process::{Child, Command, Stdio},
    sync::{Arc, OnceLock},
    time::{Duration, Instant},
};

use bytes::Bytes;
use criterion::{criterion_group, criterion_main, Criterion, SamplingMode};
use http::{Method, Request, Response, StatusCode};
use portal::{
    ActionValidity, ChannelGrant, DropspotCommunityConfig, DropspotReadState,
    DropspotRendezvousProvider, DropspotServerTarget, OperatorPolicy, PeerPolicy, PortalChannel,
    PortalListener, PortalSession, PortalTrustProfile, RendezvousContext, SystemClock,
    ACTION_EXPIRES_HEADER, ACTION_ID_HEADER, ACTION_NOT_BEFORE_HEADER, ACTION_SEQUENCE_HEADER,
    DROPSPOT_COMMUNITY_SIZE, SESSION_PROOF_HEADER,
};
use tokio::{
    runtime::{Builder, Runtime},
    sync::oneshot,
};

const REPORT_SAMPLES: usize = 16;
static REPORT_WRITTEN: OnceLock<()> = OnceLock::new();

#[derive(Clone)]
struct Profiles {
    endpoint: Arc<PortalTrustProfile>,
    operator: Arc<PortalTrustProfile>,
    grant: ChannelGrant,
    selector: portal::GrantSelector,
}

struct ReferenceCommunity {
    children: Vec<Child>,
    config: DropspotCommunityConfig,
}

struct JourneyHarness {
    runtime: Runtime,
    binary: PathBuf,
    profiles: Profiles,
}

#[derive(Clone)]
struct Span {
    lane: &'static str,
    name: &'static str,
    start_ns: f64,
    duration_ns: f64,
}

struct JourneySample {
    total_ns: f64,
    spans: Vec<Span>,
}

struct AggregateSpan {
    lane: &'static str,
    name: &'static str,
    start_ns: f64,
    duration_ns: f64,
}

impl ReferenceCommunity {
    async fn start(binary: &PathBuf) -> Self {
        let reserved = (0..DROPSPOT_COMMUNITY_SIZE)
            .map(|_| {
                let socket = UdpSocket::bind("127.0.0.1:0").expect("dropspot socket");
                socket.local_addr().expect("dropspot address")
            })
            .collect::<Vec<_>>();
        let mut targets = Vec::with_capacity(DROPSPOT_COMMUNITY_SIZE);
        let mut children = Vec::with_capacity(DROPSPOT_COMMUNITY_SIZE);
        for (index, address) in reserved.iter().enumerate() {
            let child = Command::new(binary)
                .arg(address.to_string())
                .arg("--endpoint")
                .arg(index.to_string())
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .expect("reference dropspot process");
            targets.push(
                DropspotServerTarget::new(format!("dropspot-{index:02}"), address.to_string())
                    .expect("dropspot target"),
            );
            children.push(child);
        }
        let config = DropspotCommunityConfig::new(targets).expect("dropspot community config");
        wait_for_community(&config).await;
        Self { children, config }
    }
}

async fn wait_for_community(config: &DropspotCommunityConfig) {
    tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            if let Ok(observations) = portal::probe_dropspot_reads(config).await {
                if observations.len() == DROPSPOT_COMMUNITY_SIZE
                    && observations.iter().all(|observation| {
                        matches!(
                            observation.state,
                            DropspotReadState::Empty | DropspotReadState::Present { .. }
                        )
                    })
                {
                    return;
                }
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("reference community readiness timed out");
}

impl Drop for ReferenceCommunity {
    fn drop(&mut self) {
        for child in &mut self.children {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

impl JourneyHarness {
    fn new() -> Self {
        Self {
            runtime: Builder::new_multi_thread()
                .enable_all()
                .build()
                .expect("benchmark runtime"),
            binary: reference_binary(),
            profiles: profiles(),
        }
    }

    fn run(&self, nonce: u64) -> JourneySample {
        let profiles = self.profiles.clone();
        let binary = self.binary.clone();
        self.runtime
            .block_on(async move {
                let community = ReferenceCommunity::start(&binary).await;
                let origin = Instant::now();
                let listener = PortalListener::bind(
                    profiles.endpoint.clone(),
                    "endpoint.test",
                    "127.0.0.1:0".parse().expect("listener address"),
                )
                .expect("portal listener");
                let rendezvous = RendezvousContext::new_with_nonce(
                    listener.local_addr().expect("listener address").to_string(),
                    "endpoint.test",
                    [(nonce % 256) as u8; 32],
                )
                .expect("rendezvous");
                let mut endpoint_session = PortalSession::new(
                    DropspotRendezvousProvider::from_config(
                        &community.config,
                        profiles.endpoint.clone(),
                    )
                    .expect("endpoint provider"),
                    PortalChannel::from_grant(&profiles.grant),
                    profiles.endpoint.clone(),
                    profiles.selector.clone(),
                )
                .expect("endpoint session");
                let mut operator_session = PortalSession::new(
                    DropspotRendezvousProvider::from_config(
                        &community.config,
                        profiles.operator.clone(),
                    )
                    .expect("operator provider"),
                    PortalChannel::from_grant(&profiles.grant),
                    profiles.operator.clone(),
                    profiles.selector.clone(),
                )
                .expect("operator session");
                let (response_read_sender, response_read_receiver) = oneshot::channel();
                let endpoint_task = tokio::spawn(async move {
                    let mut spans = Vec::new();
                    let announce_started = Instant::now();
                    let _publication = endpoint_session
                        .announce(rendezvous.clone())
                        .await
                        .map_err(|error| error.to_string())?;
                    spans.push(span("Endpoint", "announce", announce_started, origin));

                    let accept_started = Instant::now();
                    let incoming = listener.accept().await.map_err(|error| error.to_string())?;
                    endpoint_session
                        .accept(incoming)
                        .await
                        .map_err(|error| error.to_string())?;
                    spans.push(span("Endpoint", "accept", accept_started, origin));

                    let action_started = Instant::now();
                    let mut request = endpoint_session
                        .next_request()
                        .await
                        .map_err(|error| error.to_string())?
                        .ok_or_else(|| "request stream closed".to_owned())?;
                    let body = portal::collect_server_body(&mut request.stream)
                        .await
                        .map_err(|error| format!("request body: {error:?}"))?;
                    if body != b"journey-payload" {
                        return Err("unexpected request body".to_owned());
                    }
                    request
                        .stream
                        .send_response(Response::builder().status(StatusCode::OK).body(()).unwrap())
                        .await
                        .map_err(|error| format!("response headers: {error:?}"))?;
                    request
                        .stream
                        .send_data(Bytes::from_static(b"journey-response"))
                        .await
                        .map_err(|error| format!("response body: {error:?}"))?;
                    request
                        .stream
                        .finish()
                        .await
                        .map_err(|error| format!("response finish: {error:?}"))?;
                    spans.push(span("Endpoint", "serve action", action_started, origin));
                    response_read_receiver
                        .await
                        .map_err(|_| "response read signal closed".to_owned())?;
                    endpoint_session
                        .close()
                        .await
                        .map_err(|error| error.to_string())?;
                    Ok::<Vec<Span>, String>(spans)
                });

                let discover_started = Instant::now();
                let discovered = operator_session
                    .discover()
                    .await
                    .map_err(|error| error.to_string())?;
                let mut spans = vec![span(
                    "Dropspot",
                    "discover community",
                    discover_started,
                    origin,
                )];

                let connect_started = Instant::now();
                operator_session
                    .connect(discovered)
                    .await
                    .map_err(|error| error.to_string())?;
                spans.push(span("Operator", "connect", connect_started, origin));

                let agreement = operator_session.agreement().expect("agreement");
                let window = agreement
                    .action_window()
                    .map_err(|error| error.to_string())?;
                let action = ActionValidity::new(
                    "journey-action",
                    1,
                    operator_session.session_nonce().expect("session nonce"),
                    window.earliest_millis(),
                    window.latest_millis(),
                )
                .map_err(|error| error.to_string())?;
                let proof = operator_session
                    .action_proof_hex(&action)
                    .map_err(|error| error.to_string())?;
                let request = Request::builder()
                    .method(Method::POST)
                    .uri("https://endpoint.test/journey")
                    .header(SESSION_PROOF_HEADER, proof)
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
                    .body(())
                    .map_err(|error| error.to_string())?;
                let action_started = Instant::now();
                let mut stream = operator_session
                    .send_request(request)
                    .await
                    .map_err(|error| error.to_string())?;
                stream
                    .send_data(Bytes::from_static(b"journey-payload"))
                    .await
                    .map_err(|error| format!("request body: {error:?}"))?;
                stream
                    .finish()
                    .await
                    .map_err(|error| format!("request finish: {error:?}"))?;
                let response = stream
                    .recv_response()
                    .await
                    .map_err(|error| format!("response: {error:?}"))?;
                if response.status() != StatusCode::OK {
                    return Err(format!("unexpected response status: {}", response.status()));
                }
                let response_body = portal::collect_client_body(&mut stream)
                    .await
                    .map_err(|error| format!("response body: {error:?}"))?;
                if response_body != b"journey-response" {
                    return Err("unexpected response body".to_owned());
                }
                response_read_sender
                    .send(())
                    .map_err(|_| "response read signal closed".to_owned())?;
                spans.push(span("Operator", "action", action_started, origin));
                operator_session
                    .close()
                    .await
                    .map_err(|error| error.to_string())?;

                let endpoint_spans = endpoint_task.await.map_err(|error| error.to_string())??;
                spans.extend(endpoint_spans);
                drop(community);
                Ok::<JourneySample, String>(JourneySample {
                    total_ns: origin.elapsed().as_nanos() as f64,
                    spans,
                })
            })
            .unwrap_or_else(|error| panic!("journey benchmark failed: {error}"))
    }
}

fn reference_binary() -> PathBuf {
    if let Some(path) = std::env::var_os("PORTAL_DROPSPOT_REFERENCE_BIN") {
        return PathBuf::from(path);
    }
    let workspace = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("workspace")
        .to_owned();
    let target = std::env::var_os("CARGO_TARGET_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| workspace.join("target"));
    let profile_directory = if cfg!(debug_assertions) {
        "debug"
    } else {
        "release"
    };
    let binary = target.join(profile_directory).join(if cfg!(windows) {
        "portal-dropspot-reference.exe"
    } else {
        "portal-dropspot-reference"
    });
    if binary.exists() {
        return binary;
    }
    let mut command = Command::new("cargo");
    command
        .current_dir(&workspace)
        .args(["build", "-p", "portal-dropspot-reference"]);
    if !cfg!(debug_assertions) {
        command.arg("--release");
    }
    let status = command.status().expect("build reference process");
    assert!(status.success(), "reference process build failed");
    binary
}

fn profiles() -> Profiles {
    let root = portal::mint::mint_root().expect("root");
    let endpoint = portal::mint::mint_portal(&root).expect("endpoint");
    let operator = portal::mint::mint_portal(&root).expect("operator");
    let grant = ChannelGrant::new(
        "journey-benchmark",
        "portal.journey.test",
        [0x5a; 32],
        1,
        operator.identity_certificate_digest(),
        endpoint.identity_certificate_digest(),
    )
    .expect("grant");
    let selector = grant.selector_for_policy();
    let peer = PeerPolicy::new(
        "endpoint.test",
        endpoint.identity_certificate_digest(),
        endpoint.discovery_encryption_public_key(),
        endpoint.discovery_verification_public_key(),
        vec![selector.clone()],
    )
    .expect("peer policy");
    let operator_policy = OperatorPolicy::new(
        operator.identity_certificate_digest(),
        "operator.test",
        operator.discovery_encryption_public_key(),
        operator.discovery_verification_public_key(),
        vec![selector.clone()],
    )
    .expect("operator policy");
    let endpoint_profile = endpoint
        .profile_builder("endpoint.test")
        .expect("endpoint profile builder")
        .clock(Arc::new(SystemClock))
        .peer_policy(peer.clone())
        .operator_policy(operator_policy.clone())
        .channel_grant(grant.clone())
        .build()
        .expect("endpoint profile");
    let operator_profile = operator
        .profile_builder("operator.test")
        .expect("operator profile builder")
        .clock(Arc::new(SystemClock))
        .peer_policy(peer)
        .operator_policy(operator_policy)
        .channel_grant(grant.clone())
        .build()
        .expect("operator profile");
    Profiles {
        endpoint: endpoint_profile,
        operator: operator_profile,
        grant,
        selector,
    }
}

fn span(lane: &'static str, name: &'static str, started: Instant, origin: Instant) -> Span {
    Span {
        lane,
        name,
        start_ns: started.saturating_duration_since(origin).as_nanos() as f64,
        duration_ns: started.elapsed().as_nanos() as f64,
    }
}

fn register(criterion: &mut Criterion) {
    let harness = JourneyHarness::new();
    let mut group = criterion.benchmark_group("e2e_journey");
    group.sample_size(10);
    group.sampling_mode(SamplingMode::Flat);
    let mut nonce = 1_u64;
    group.bench_function("dropspot_to_tunnel_journey", |bencher| {
        bencher.iter_custom(|iterations| {
            if REPORT_WRITTEN.set(()).is_ok() {
                let mut report_samples = Vec::with_capacity(REPORT_SAMPLES);
                for _ in 0..REPORT_SAMPLES {
                    report_samples.push(harness.run(nonce));
                    nonce = nonce.wrapping_add(1);
                }
                write_report(&report_samples);
            }
            let started = Instant::now();
            for _ in 0..iterations {
                harness.run(nonce);
                nonce = nonce.wrapping_add(1);
            }
            started.elapsed()
        });
    });
    group.finish();
}

fn aggregate(samples: &[JourneySample]) -> (f64, Vec<AggregateSpan>) {
    let total_mean_ns =
        samples.iter().map(|sample| sample.total_ns).sum::<f64>() / samples.len() as f64;
    let mut grouped: BTreeMap<(&'static str, &'static str), Vec<(f64, f64)>> = BTreeMap::new();
    for sample in samples {
        let mut per_sample: BTreeMap<(&'static str, &'static str), (f64, f64)> = BTreeMap::new();
        for span in &sample.spans {
            let entry = per_sample
                .entry((span.lane, span.name))
                .or_insert((span.start_ns, 0.0));
            entry.0 = entry.0.min(span.start_ns);
            entry.1 += span.duration_ns;
        }
        for (key, value) in per_sample {
            grouped.entry(key).or_default().push(value);
        }
    }
    let aggregates = grouped
        .into_iter()
        .map(|((lane, name), values)| AggregateSpan {
            lane,
            name,
            start_ns: values.iter().map(|value| value.0).sum::<f64>() / values.len() as f64,
            duration_ns: values.iter().map(|value| value.1).sum::<f64>() / values.len() as f64,
        })
        .collect();
    (total_mean_ns, aggregates)
}

fn write_report(samples: &[JourneySample]) {
    if samples.is_empty() {
        return;
    }
    let (total_mean_ns, spans) = aggregate(samples);
    let target = target_directory();
    std::fs::create_dir_all(&target).expect("target directory");
    std::fs::write(
        target.join("portal-e2e-swimlane.svg"),
        render_svg(samples.len(), total_mean_ns, &spans),
    )
    .expect("e2e swimlane");
    std::fs::write(
        target.join("portal-e2e-timing.json"),
        render_json(samples.len(), total_mean_ns, &spans),
    )
    .expect("e2e timing");
}

fn target_directory() -> PathBuf {
    std::env::var_os("CARGO_TARGET_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("..")
                .join("target")
        })
}

fn render_json(samples: usize, total_mean_ns: f64, spans: &[AggregateSpan]) -> String {
    let spans = spans
        .iter()
        .map(|span| {
            format!(
                "{{\"lane\":\"{}\",\"name\":\"{}\",\"start_ns\":{:.3},\"duration_ns\":{:.3}}}",
                span.lane, span.name, span.start_ns, span.duration_ns
            )
        })
        .collect::<Vec<_>>()
        .join(",");
    format!(
        "{{\"samples\":{},\"total_mean_ns\":{:.3},\"spans\":[{}]}}\n",
        samples, total_mean_ns, spans
    )
}

fn render_svg(samples: usize, total_mean_ns: f64, spans: &[AggregateSpan]) -> String {
    let left = 250.0;
    let width = 960.0;
    let scale = width / total_mean_ns.max(1.0);
    let mut body = String::new();
    for span in spans {
        let y = match span.lane {
            "Endpoint" => 70.0,
            "Dropspot" => 125.0,
            _ => 180.0,
        };
        let x = left + span.start_ns * scale;
        let bar_width = (span.duration_ns * scale).max(1.0);
        let color = match span.lane {
            "Endpoint" => "#f59e0b",
            "Dropspot" => "#16a34a",
            _ => "#2563eb",
        };
        body.push_str(&format!(
            "<rect x=\"{x:.1}\" y=\"{y:.1}\" width=\"{bar_width:.1}\" height=\"32\" fill=\"{color}\"><title>{}: {:.1} ns</title></rect>",
            span.name, span.duration_ns
        ));
    }
    format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"1240\" height=\"260\" viewBox=\"0 0 1240 260\"><style>text{{font:14px sans-serif;fill:#111827}}.title{{font-size:20px;font-weight:700}}</style><text x=\"24\" y=\"30\" class=\"title\">Portal dropspot-to-tunnel journey ({samples} samples)</text><text x=\"24\" y=\"90\">Endpoint</text><text x=\"24\" y=\"145\">Dropspot</text><text x=\"24\" y=\"200\">Operator</text>{body}<text x=\"24\" y=\"240\">Mean total: {total_mean_ns:.1} ns</text></svg>"
    )
}

criterion_group!(journey, register);
criterion_main!(journey);
