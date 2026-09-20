use criterion::{black_box, Criterion};
use portal::{
    build_tunnel_context, stage5_fields, ActionValidity, RendezvousBootstrap, WakeTimeAgreement,
};

use super::fixture::fixture;

pub(crate) fn register(criterion: &mut Criterion) {
    let fixture = fixture(1);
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
    let exporter = [0x55; 32];
    let action = ActionValidity::new("benchmark-action", 1, nonce, 1_000, 2_000).expect("action");
    let fields = stage5_fields(
        action.action_id(),
        action.sequence(),
        action.not_before_millis(),
        action.expires_at_millis(),
    )
    .expect("fields");

    criterion.bench_function("wake_time_agreement_negotiate", |bencher| {
        bencher.iter(|| {
            black_box(
                WakeTimeAgreement::negotiate(nonce, 1_000, 1_100, 1_110, 1_010, 250, 60_000)
                    .expect("agreement"),
            )
        });
    });
    criterion.bench_function("stage5_exporter_bound_proof", |bencher| {
        bencher.iter(|| {
            black_box(
                fixture
                    .grant
                    .mac_capability()
                    .proof(&exporter, &context, 5, &fields)
                    .expect("proof"),
            )
        });
    });
}
