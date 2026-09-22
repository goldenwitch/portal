# Protocol Benchmarks

Criterion benchmarks for the Portal protocol stages. The fixture uses a
16-Dropspot community with one 16-slot, 64 KiB Dropspot per endpoint and quorum
width 4.

Run the suite:

```powershell
cargo bench -p portal --bench protocol -- --output-format bencher
```

Generate the scale ledger and swimlane:

```powershell
cargo bench -p portal --bench protocol -- scale_validation --output-format bencher
```

The run writes `target/portal-benchmark-scale.json` and
`target/portal-benchmark-swimlane.svg`.

Measure the loopback dropspot-to-tunnel journey:

```powershell
cargo bench -p portal-dropspot-reference --bench journey -- dropspot_to_tunnel_journey --output-format bencher
```

That run writes `target/portal-e2e-timing.json` and
`target/portal-e2e-swimlane.svg`.

Journey placement:

```text
announce -> discovery seal -> dropspot POST
dropspot GET -> snapshot wire -> discovery open -> quorum -> discover
connect / accept -> time agreement -> action proof -> application request
```

## Catalog

### `discovery_seal_64k`

Measures one PDP2 publication packet: bootstrap encoding, discovery context,
Ed25519 signing, fixed padding, HPKE sealing, 64 KiB packet construction, and
fresh encapsulation entropy.

Implementation: [`PortalChannelCodec::seal`](../src/discovery/codec.rs) and
[`discovery::packet::seal`](../src/discovery/packet.rs).

E2E position: endpoint `announce` -> `publish_once` -> `publish_window` ->
packet seal -> dropspot POST, exercised by
[`portal_discovers_and_tunnels_through_the_well_known_dropspot`](../../portal-dropspot-server/src/lib.rs).

### `discovery_open_64k`

Measures one 64 KiB PDP2 packet open: HPKE decapsulation, authenticated padding
parsing, bootstrap parsing, strict Ed25519 verification, policy checks, and
authenticated candidate construction.

Implementation: [`PortalChannelCodec::decode_with_generation`](../src/discovery/codec.rs)
and [`discovery::packet::open`](../src/discovery/packet.rs).

E2E position: `resolve` -> `read_round` ->
[`QuorumAccumulator::inspect_snapshot`](../src/quorum.rs) for each occupied
dropspot slot.

### `quorum_select_width_4`

Measures candidate grouping, contiguous-round search, distinct-endpoint
matching, buffered generation/start ranking, and selected-block construction
for the width-4 quorum.

Implementation: [`select_contiguous_block`](../src/quorum.rs).

E2E position: the selection step after authenticated dropspot candidates enter the
quorum accumulator and before continuity commit during `discover`.

### `quorum_inspect_width_4`

Measures four complete discovery opens plus candidate creation, duplicate
handling, buffering, and selection attempts in a fresh width-4 accumulator.

Implementation: [`QuorumAccumulator::inspect_snapshot`](../src/quorum.rs) and
[`PortalChannelCodec::decode_with_generation`](../src/discovery/codec.rs).

E2E position: each dropspot snapshot returned by `read_round` during operator-side
`resolve`; refresh and retention composition is covered by
[`transport/tests.rs`](../src/transport/tests.rs).

### `encode_full_endpoint_snapshot`

Measures serialization of one occupied 16-slot endpoint snapshot, including
slot metadata, revisions, and sixteen 64 KiB opaque packet bodies.

Implementation: [`encode_snapshot`](../src/transport/dropspot_wire.rs).

E2E position: dropspot read request -> in-memory dropspot snapshot -> native dropspot
server response body in [`portal-dropspot-server/src/lib.rs`](../../portal-dropspot-server/src/lib.rs).

### `decode_full_endpoint_snapshot`

Measures parsing and reconstruction of the 16-slot endpoint snapshot,
including framing, slot validation, packet-size validation, allocation, and
packet copying.

Implementation: [`decode_snapshot`](../src/transport/dropspot_wire.rs).

E2E position: native dropspot HTTP/3 response body -> Portal transport snapshot ->
opaque packets passed to discovery open.

### `wake_time_agreement_negotiate`

Measures checked timestamp arithmetic, network-delay estimation, symmetric
clock-offset calculation, rounding uncertainty, lifetime calculation, and
agreement construction.

Implementation: [`WakeTimeAgreement::negotiate`](../src/time.rs).

E2E position: authenticated tunnel opening during `/portal.v2.Portal/Time` and
`/portal.v2.Portal/Time/Confirm`, before application requests.

### `stage5_exporter_bound_proof`

Measures stage-5 action field encoding, tunnel-context hashing, and the
exporter-bound HMAC-SHA256 proof construction.

Implementation: [`ChannelMacCapability::proof`](../src/trust/keys.rs) and
[`exporter_bound_proof`](../src/trust/proof.rs).

E2E position: `PortalClientSession::action_proof_hex` -> authenticated
application request -> `PortalServerSession::next_request`, with connection
binding and action behavior covered by
[`tunnel_identity.rs`](../tests/tunnel_identity.rs).

### `scale_validation`

Measures 256 repeated four-endpoint protocol chains and records the mean for
each independently measured stage, the composed-chain mean, their arithmetic
difference, and the sample count.

Implementation: [`protocol/scale.rs`](protocol/scale.rs).

E2E position: publication packet -> endpoint snapshots -> discovery candidates
-> quorum selection -> time agreement -> action proof. The chain follows the
stages exercised by
[`portal_discovers_and_tunnels_through_the_well_known_dropspot`](../../portal-dropspot-server/src/lib.rs).

### `dropspot_to_tunnel_journey`

Measures repeated dropspot publication, dropspot reads, authenticated discovery,
direct QUIC/HTTP/3 connection setup, time agreement, action proof, request,
and response handling.

Implementation: [`portal-dropspot-server/benches/journey.rs`](../../portal-dropspot-server/benches/journey.rs).

E2E position: the complete endpoint `announce` -> operator `discover` ->
operator `connect` -> authenticated application request path, using the native
dropspot server and an in-process Portal listener.
