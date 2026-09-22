use std::{fs, hint::black_box, path::PathBuf, sync::OnceLock, time::Instant};

use criterion::{Criterion, SamplingMode};
use portal::{
    build_tunnel_context, decode_snapshot, encode_snapshot, select_contiguous_block, stage5_fields,
    ActionValidity, DropspotEndpoint, DropspotEndpointSnapshot, DropspotPacket, DropspotSlotRecord,
    PortalChannelCodec, RendezvousBootstrap, RoundCandidate, WakeTimeAgreement,
    DROPSPOT_PACKET_BYTES, DROPSPOT_SLOT_COUNT,
};

use super::fixture::{fixture, Fixture};

const SCALE_SAMPLES: usize = 256;
const SWIMLANE_WIDTH: f64 = 960.0;
const SWIMLANE_LEFT: f64 = 250.0;

static REPORT_WRITTEN: OnceLock<()> = OnceLock::new();

struct Prepared {
    fixture: Fixture,
    endpoints: Vec<DropspotEndpoint>,
    endpoint_codec: PortalChannelCodec,
    operator_codec: PortalChannelCodec,
    packets: Vec<DropspotPacket>,
    snapshots: Vec<DropspotEndpointSnapshot>,
    encoded_snapshots: Vec<Vec<u8>>,
    candidates: Vec<RoundCandidate>,
    nonce: [u8; 32],
    context: Vec<u8>,
    exporter: [u8; 32],
    fields: Vec<u8>,
}

struct StageMeasurement {
    name: &'static str,
    lane: &'static str,
    mean_ns: f64,
}

pub(crate) fn register(criterion: &mut Criterion) {
    let mut group = criterion.benchmark_group("scale_validation");
    group.sample_size(10);
    group.sampling_mode(SamplingMode::Flat);
    group.bench_function("scale_validation", |bencher| {
        bencher.iter_custom(|iterations| {
            let prepared = prepare();
            if REPORT_WRITTEN.set(()).is_ok() {
                write_report(&prepared);
            }
            let started = Instant::now();
            for _ in 0..iterations {
                run_chain(&prepared);
            }
            started.elapsed()
        });
    });
    group.finish();
}

fn prepare() -> Prepared {
    let fixture = fixture(4);
    let endpoints = (0..4)
        .map(|index| DropspotEndpoint::from_index(index).expect("endpoint"))
        .collect::<Vec<_>>();
    let endpoint_codec =
        PortalChannelCodec::for_endpoint(fixture.endpoint_profile.clone(), fixture.grant.clone())
            .expect("endpoint codec");
    let operator_codec = PortalChannelCodec::for_operator(
        fixture.operator_profile.clone(),
        fixture.grant.clone(),
        fixture
            .operator_profile
            .peer_policy("endpoint.test")
            .expect("peer policy")
            .clone(),
    )
    .expect("operator codec");
    let packets = seal_packets(&fixture, &endpoint_codec, &endpoints);
    let snapshots = endpoints
        .iter()
        .zip(packets.iter())
        .map(|(endpoint, packet)| snapshot_for(*endpoint, packet))
        .collect::<Vec<_>>();
    let encoded_snapshots = snapshots.iter().map(encode_snapshot).collect::<Vec<_>>();
    let candidates = packets
        .iter()
        .zip(endpoints.iter())
        .map(|(packet, endpoint)| {
            let decoded = operator_codec
                .decode_with_generation(*endpoint, packet)
                .expect("decode")
                .expect("candidate");
            RoundCandidate {
                endpoint: *endpoint,
                generation: decoded.generation(),
                round: decoded.round(),
                payload: decoded.payload.clone(),
                endpoint_identity_digest: *decoded.peer_policy.endpoint_identity_digest(),
            }
        })
        .collect::<Vec<_>>();
    let nonce = [0x66; 32];
    let bootstrap = RendezvousBootstrap::new(
        fixture.rendezvous.address(),
        fixture.rendezvous.server_name(),
        nonce,
    )
    .expect("bootstrap");
    let context = build_tunnel_context(
        &bootstrap,
        fixture.grant.domain(),
        fixture.grant.channel_id(),
        fixture.grant.operator_identity_digest(),
        fixture.grant.endpoint_identity_digest(),
    )
    .expect("context");
    let action = ActionValidity::new("benchmark-action", 1, nonce, 1_000, 2_000).expect("action");
    let fields = stage5_fields(
        action.action_id(),
        action.sequence(),
        action.not_before_millis(),
        action.expires_at_millis(),
    )
    .expect("fields");

    Prepared {
        fixture,
        endpoints,
        endpoint_codec,
        operator_codec,
        packets,
        snapshots,
        encoded_snapshots,
        candidates,
        nonce,
        context,
        exporter: [0x55; 32],
        fields,
    }
}

fn seal_packets(
    fixture: &Fixture,
    codec: &PortalChannelCodec,
    endpoints: &[DropspotEndpoint],
) -> Vec<DropspotPacket> {
    endpoints
        .iter()
        .enumerate()
        .map(|(index, endpoint)| {
            codec
                .seal(*endpoint, 7, index as u64, &fixture.rendezvous)
                .expect("packet")
        })
        .collect()
}

fn snapshot_for(endpoint: DropspotEndpoint, packet: &DropspotPacket) -> DropspotEndpointSnapshot {
    let filler = DropspotPacket::new(vec![0; DROPSPOT_PACKET_BYTES]);
    let slots = (0..DROPSPOT_SLOT_COUNT)
        .map(|slot| {
            let packet = if slot == 0 {
                packet.clone()
            } else {
                filler.clone()
            };
            DropspotSlotRecord::new(slot, slot as u64 + 1, packet).expect("slot")
        })
        .collect();
    DropspotEndpointSnapshot::new(endpoint, slots).expect("snapshot")
}

fn measure<F>(name: &'static str, lane: &'static str, operation: F) -> StageMeasurement
where
    F: FnMut(),
{
    let mut operation = operation;
    let started = Instant::now();
    for _ in 0..SCALE_SAMPLES {
        operation();
    }
    let mean_ns = started.elapsed().as_nanos() as f64 / SCALE_SAMPLES as f64;
    StageMeasurement {
        name,
        lane,
        mean_ns,
    }
}

fn independent_measurements(prepared: &Prepared) -> Vec<StageMeasurement> {
    vec![
        measure("seal x4", "Endpoint", || {
            black_box(seal_packets(
                &prepared.fixture,
                &prepared.endpoint_codec,
                &prepared.endpoints,
            ));
        }),
        measure("snapshot encode x4", "Dropspot", || {
            for snapshot in &prepared.snapshots {
                black_box(encode_snapshot(snapshot));
            }
        }),
        measure("snapshot decode x4", "Dropspot", || {
            for (endpoint, encoded) in prepared
                .endpoints
                .iter()
                .zip(prepared.encoded_snapshots.iter())
            {
                black_box(decode_snapshot(*endpoint, encoded).expect("snapshot"));
            }
        }),
        measure("open x4", "Operator", || {
            for (endpoint, packet) in prepared.endpoints.iter().zip(prepared.packets.iter()) {
                black_box(
                    prepared
                        .operator_codec
                        .decode_with_generation(*endpoint, packet)
                        .expect("decode"),
                );
            }
        }),
        measure("quorum select", "Operator", || {
            black_box(select_contiguous_block(&prepared.candidates, 4, None));
        }),
        measure("time agreement", "Operator", || {
            black_box(
                WakeTimeAgreement::negotiate(
                    prepared.nonce,
                    1_000,
                    1_100,
                    1_110,
                    1_010,
                    250,
                    60_000,
                )
                .expect("agreement"),
            );
        }),
        measure("stage-5 proof", "Operator", || {
            black_box(
                prepared
                    .fixture
                    .grant
                    .mac_capability()
                    .proof(&prepared.exporter, &prepared.context, 5, &prepared.fields)
                    .expect("proof"),
            );
        }),
    ]
}

fn run_chain(prepared: &Prepared) {
    let packets = seal_packets(
        &prepared.fixture,
        &prepared.endpoint_codec,
        &prepared.endpoints,
    );
    let mut candidates = Vec::with_capacity(packets.len());
    for (endpoint, packet) in prepared.endpoints.iter().zip(packets.iter()) {
        let snapshot = snapshot_for(*endpoint, packet);
        let encoded = encode_snapshot(&snapshot);
        let decoded_snapshot = decode_snapshot(*endpoint, &encoded).expect("snapshot");
        let decoded = prepared
            .operator_codec
            .decode_with_generation(*endpoint, decoded_snapshot.slots()[0].packet())
            .expect("decode")
            .expect("candidate");
        candidates.push(RoundCandidate {
            endpoint: *endpoint,
            generation: decoded.generation(),
            round: decoded.round(),
            payload: decoded.payload.clone(),
            endpoint_identity_digest: *decoded.peer_policy.endpoint_identity_digest(),
        });
    }
    black_box(select_contiguous_block(&candidates, 4, None));
    black_box(
        WakeTimeAgreement::negotiate(prepared.nonce, 1_000, 1_100, 1_110, 1_010, 250, 60_000)
            .expect("agreement"),
    );
    black_box(
        prepared
            .fixture
            .grant
            .mac_capability()
            .proof(&prepared.exporter, &prepared.context, 5, &prepared.fields)
            .expect("proof"),
    );
}

fn write_report(prepared: &Prepared) {
    let stages = independent_measurements(prepared);
    let independent_sum_ns: f64 = stages.iter().map(|stage| stage.mean_ns).sum();
    let started = Instant::now();
    for _ in 0..SCALE_SAMPLES {
        run_chain(prepared);
    }
    let composed_mean_ns = started.elapsed().as_nanos() as f64 / SCALE_SAMPLES as f64;
    let difference_ns = composed_mean_ns - independent_sum_ns;
    let target = target_directory();
    fs::create_dir_all(&target).expect("target directory");
    let svg_path = target.join("portal-benchmark-swimlane.svg");
    let json_path = target.join("portal-benchmark-scale.json");
    fs::write(
        &svg_path,
        render_svg(&stages, independent_sum_ns, composed_mean_ns, difference_ns),
    )
    .expect("swimlane");
    fs::write(
        &json_path,
        render_json(&stages, independent_sum_ns, composed_mean_ns, difference_ns),
    )
    .expect("scale report");
    println!("scale report: {}", svg_path.display());
    println!("scale data: {}", json_path.display());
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

fn render_json(
    stages: &[StageMeasurement],
    independent_sum_ns: f64,
    composed_mean_ns: f64,
    difference_ns: f64,
) -> String {
    let stage_json = stages
        .iter()
        .map(|stage| {
            format!(
                "{{\"name\":\"{}\",\"lane\":\"{}\",\"mean_ns\":{:.3}}}",
                stage.name, stage.lane, stage.mean_ns
            )
        })
        .collect::<Vec<_>>()
        .join(",");
    format!(
        "{{\"samples\":{},\"independent_sum_ns\":{:.3},\"composed_mean_ns\":{:.3},\"difference_ns\":{:.3},\"stages\":[{}]}}\n",
        SCALE_SAMPLES, independent_sum_ns, composed_mean_ns, difference_ns, stage_json
    )
}

fn render_svg(
    stages: &[StageMeasurement],
    independent_sum_ns: f64,
    composed_mean_ns: f64,
    difference_ns: f64,
) -> String {
    let max_ns = independent_sum_ns.max(composed_mean_ns).max(1.0);
    let scale = SWIMLANE_WIDTH / max_ns;
    let mut cursor_ns = 0.0;
    let mut body = String::new();
    for stage in stages {
        let y = match stage.lane {
            "Endpoint" => 70.0,
            "Dropspot" => 125.0,
            _ => 180.0,
        };
        let x = SWIMLANE_LEFT + cursor_ns * scale;
        let width = (stage.mean_ns * scale).max(1.0);
        body.push_str(&format!(
            "<rect x=\"{x:.1}\" y=\"{y:.1}\" width=\"{width:.1}\" height=\"32\" fill=\"#2563eb\"><title>{}: {:.1} ns</title></rect>",
            stage.name, stage.mean_ns
        ));
        body.push_str(&format!(
            "<text x=\"{:.1}\" y=\"{:.1}\" class=\"label\">{}</text>",
            x + 4.0,
            y + 21.0,
            stage.name
        ));
        cursor_ns += stage.mean_ns;
    }
    let composed_width = (composed_mean_ns * scale).max(1.0);
    let sum_width = (independent_sum_ns * scale).max(1.0);
    body.push_str(&format!(
        "<rect x=\"{SWIMLANE_LEFT}\" y=\"245\" width=\"{sum_width:.1}\" height=\"18\" fill=\"#93c5fd\"><title>independent sum: {independent_sum_ns:.1} ns</title></rect>"
    ));
    body.push_str(&format!(
        "<rect x=\"{SWIMLANE_LEFT}\" y=\"275\" width=\"{composed_width:.1}\" height=\"18\" fill=\"#111827\"><title>composed chain: {composed_mean_ns:.1} ns</title></rect>"
    ));
    format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"1240\" height=\"340\" viewBox=\"0 0 1240 340\"><style>text{{font:14px sans-serif;fill:#111827}}.title{{font-size:20px;font-weight:700}}.label{{fill:white;font-size:11px}}</style><text x=\"24\" y=\"30\" class=\"title\">Portal protocol chain timing ({SCALE_SAMPLES} samples)</text><text x=\"24\" y=\"90\">Endpoint</text><text x=\"24\" y=\"145\">Dropspot</text><text x=\"24\" y=\"200\">Operator</text>{body}<text x=\"24\" y=\"259\">Independent sum</text><text x=\"24\" y=\"289\">Composed chain</text><text x=\"24\" y=\"320\">Difference: {difference_ns:.1} ns</text></svg>"
    )
}
