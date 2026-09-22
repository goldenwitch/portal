use criterion::{black_box, BatchSize, Criterion};
use portal::{
    select_contiguous_block, DropspotEndpoint, PortalChannelCodec, ProtocolPayload,
    QuorumAccumulator, RoundCandidate,
};

use super::fixture::fixture;

pub(crate) fn register(criterion: &mut Criterion) {
    let fixture = fixture(4);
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
    let endpoints = (0..4)
        .map(|index| DropspotEndpoint::from_index(index).expect("endpoint"))
        .collect::<Vec<_>>();
    let packets = endpoints
        .iter()
        .enumerate()
        .map(|(index, endpoint)| {
            endpoint_codec
                .seal(*endpoint, 7, index as u64, &fixture.rendezvous)
                .expect("packet")
        })
        .collect::<Vec<_>>();
    let candidates = endpoints
        .iter()
        .enumerate()
        .map(|(index, endpoint)| RoundCandidate {
            endpoint: *endpoint,
            generation: 7,
            round: index as u64,
            payload: ProtocolPayload::new(b"benchmark-payload".to_vec()),
            endpoint_identity_digest: *fixture.grant.endpoint_identity_digest(),
        })
        .collect::<Vec<_>>();

    criterion.bench_function("quorum_select_width_4", |bencher| {
        bencher.iter(|| black_box(select_contiguous_block(&candidates, 4, None)))
    });
    criterion.bench_function("quorum_inspect_width_4", |bencher| {
        bencher.iter_batched(
            || {
                QuorumAccumulator::new(fixture.channel.clone(), operator_codec.clone())
                    .expect("quorum")
            },
            |mut quorum| {
                for (endpoint, packet) in endpoints.iter().zip(packets.iter()) {
                    black_box(
                        quorum
                            .inspect_snapshot(*endpoint, [packet.clone()])
                            .expect("observation"),
                    );
                }
            },
            BatchSize::SmallInput,
        )
    });
}
