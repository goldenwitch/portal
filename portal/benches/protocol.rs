#[path = "protocol/discovery.rs"]
mod discovery;
#[path = "protocol/fixture.rs"]
mod fixture;
#[path = "protocol/quorum.rs"]
mod quorum;
#[path = "protocol/scale.rs"]
mod scale;
#[path = "protocol/snapshot.rs"]
mod snapshot;
#[path = "protocol/trust.rs"]
mod trust;

use criterion::{criterion_group, criterion_main, Criterion};

fn register(criterion: &mut Criterion) {
    discovery::register(criterion);
    quorum::register(criterion);
    scale::register(criterion);
    snapshot::register(criterion);
    trust::register(criterion);
}

criterion_group!(protocol, register);
criterion_main!(protocol);
