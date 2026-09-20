use criterion::{black_box, Criterion};
use portal::{
    decode_snapshot, encode_snapshot, BoardEndpoint, BoardEndpointSnapshot, BoardPacket,
    BoardSlotRecord, BOARD_PACKET_BYTES, BOARD_SLOT_COUNT,
};

fn full_endpoint_snapshot() -> BoardEndpointSnapshot {
    let endpoint = BoardEndpoint::from_index(0).expect("endpoint");
    let packet = BoardPacket::new(vec![0x5a; BOARD_PACKET_BYTES]);
    let slots = (0..BOARD_SLOT_COUNT)
        .map(|slot| BoardSlotRecord::new(slot, slot as u64 + 1, packet.clone()).expect("slot"))
        .collect();
    BoardEndpointSnapshot::new(endpoint, slots).expect("snapshot")
}

pub(crate) fn register(criterion: &mut Criterion) {
    let mut group = criterion.benchmark_group("board_snapshot_wire");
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
