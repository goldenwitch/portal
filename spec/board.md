# Portal board contract

This document specifies the board storage and Portal rendezvous behavior
implemented by `portal-board` and Portal's transport adapters. The storage
crate is transport-neutral; wire formats belong to the adapter that carries
the board operations.

## Opaque board surface

The board has these fixed limits:

- 16 endpoint identities (`BOARD_ENDPOINT_COUNT`);
- 16 slots per endpoint (`BOARD_SLOT_COUNT`);
- 256 KiB maximum packet size (`MAX_PACKET_BYTES`);

`BoardEndpoint::from_index` accepts indexes `0..16` and rejects `16` or
higher. `BoardProfile::standard` contains every endpoint exactly once.
`BoardPacket` is opaque bytes at this layer.

`BoardEndpointService` owns one endpoint's 16 slots. `InMemoryBoard` owns the
standard set of 16 endpoint services and delegates slot choice to a
`SlotSelector`; `SystemSlotSelector` chooses a slot from system entropy.

A post writes one packet to one endpoint. The server-side slot selector chooses
one slot; writing that slot replaces its previous record and advances its
revision. A read returns a `BoardEndpointSnapshot` containing only occupied
slots. Empty slots are not represented.

The native `portal-board-server` HTTP/3 adapter uses ALPN `h3` and carries
those operations as:

```text
POST /board/v1/endpoint/{0..15}/post
POST /board/v1/endpoint/{0..15}/read
```

Responses are:

- post success: `204 No Content`;
- post over the packet limit: `413 Payload Too Large`;
- read with no occupied slots: `204 No Content`;
- read with a snapshot: `200 OK` and a protobuf snapshot body;
- invalid endpoint: `400 Bad Request`;
- unsupported method or operation: `405 Method Not Allowed`.

The storage model itself does not encode or decode snapshots. The native HTTP/3
adapter uses a protobuf snapshot representation; other adapters may use a
different wire format as long as they preserve endpoint, slot, revision, and
opaque packet bytes. Every adapter must reject slot indexes outside `0..16`,
packets larger than 256 KiB, and duplicate slot indexes before constructing a
`BoardEndpointSnapshot`.

## Board configuration

`BoardServerTarget::new` rejects an empty id, address, or server name.
`BoardConfig::new` requires exactly 16 servers and rejects duplicate server ids.
`diagnostic_host` accepts only a non-empty DNS host without a scheme or port
and expands it to the 16 `board-00` through `board-15` targets on port 443.

Board requests use a five-second request timeout. The Portal transport supports
certificate-pinned TLS from `RendezvousContext` and a separate public-WebPKI
client configuration. Both use HTTP/3 over QUIC.

## Authenticated rendezvous

`BoardRendezvousProvider::publish_forever` creates one channel generation and
publishes every required round to every endpoint. Each round/endpoint post is
independent; a round is reported with its count of successful endpoint posts.
The publisher advances by the channel's required-round window and waits one
second between windows.

`resolve` reads endpoint snapshots concurrently. It retains authenticated
candidates across reads and asks `QuorumAccumulator` for a block with all of
these properties:

- one generation and one payload;
- the channel's required number of contiguous rounds;
- a distinct endpoint identity assigned to every round;
- a generation/round position allowed by the previous committed block;
- the highest available generation, then the highest available start round.

A block is committed only after its payload decodes as a valid
`RendezvousContext`. Commit advances continuous decryption. Payload decode
failure rejects the block and resets the decryption streak. Failed or empty
endpoint reads are retried; authenticated candidates remain buffered.

The executable proof is in `portal/src/quorum.rs`,
`portal/src/transport/rendezvous.rs`, `portal/tests/public_surface.rs`, and the
`portal-board` unit tests.
