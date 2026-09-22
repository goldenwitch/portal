use criterion::{black_box, Criterion};
use portal::{
    decode_snapshot, encode_snapshot, DropspotEndpoint, DropspotEndpointSnapshot, DropspotPacket,
    DropspotSlotRecord, DROPSPOT_PACKET_BYTES, DROPSPOT_SLOT_COUNT,
};

fn full_endpoint_snapshot() -> DropspotEndpointSnapshot {
    let endpoint = DropspotEndpoint::from_index(0).expect("endpoint");
    let packet = DropspotPacket::new(vec![0x5a; DROPSPOT_PACKET_BYTES]);
    let slots = (0..DROPSPOT_SLOT_COUNT)
        .map(|slot| DropspotSlotRecord::new(slot, slot as u64 + 1, packet.clone()).expect("slot"))
        .collect();
    DropspotEndpointSnapshot::new(endpoint, slots).expect("snapshot")
}

pub(crate) fn register(criterion: &mut Criterion) {
    let mut group = criterion.benchmark_group("dropspot_snapshot_wire");
    let snapshot = full_endpoint_snapshot();
    let encoded = encode_snapshot(&snapshot);
    let endpoint = snapshot.endpoint();
    group.bench_function("encode_full_endpoint_snapshot", |bencher| {
        bencher.iter(|| black_box(encode_snapshot(&snapshot)))
    });
    group.bench_function("decode_full_endpoint_snapshot", |bencher| {
        bencher.iter(|| black_box(decode_snapshot(endpoint, &encoded).expect("snapshot")))
    });
    group.finish();
}
