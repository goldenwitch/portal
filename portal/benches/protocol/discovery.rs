use criterion::{black_box, Criterion};
use portal::{DropspotEndpoint, PortalChannelCodec};

use super::fixture::fixture;

pub(crate) fn register(criterion: &mut Criterion) {
    let fixture = fixture(4);
    let endpoint = DropspotEndpoint::from_index(0).expect("endpoint");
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
    let packet = endpoint_codec
        .seal(endpoint, 7, 3, &fixture.rendezvous)
        .expect("packet");

    criterion.bench_function("discovery_seal_64k", |bencher| {
        bencher.iter(|| {
            black_box(
                endpoint_codec
                    .seal(endpoint, 7, 3, &fixture.rendezvous)
                    .expect("packet"),
            )
        });
    });
    criterion.bench_function("discovery_open_64k", |bencher| {
        bencher.iter(|| {
            black_box(
                operator_codec
                    .decode_with_generation(endpoint, &packet)
                    .expect("decode"),
            )
        });
    });
}
