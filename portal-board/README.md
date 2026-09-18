# Portal board storage

`portal-board` defines the transport-neutral opaque board storage contract.
The board owns 16 canonical packet slots inside each of 16 logical endpoint
identities; Portal rendezvous, cryptography, quorum, and contract meaning live
above this surface.

## Storage contract

```text
post(endpoint, packet) -> selected slot
read(endpoint) -> occupied slot records
```

A post addresses one endpoint and the storage implementation selects one of its
16 slots. Writing a selected slot replaces its previous record and increments
the endpoint revision. Reads return every occupied slot in that endpoint
snapshot. Packets are opaque to the board and are limited to 256 KiB.

The storage crate does not define HTTP, HTTP/3, QUIC, protobuf, JSON, or any
other wire encoding. Adapters construct `BoardEndpointSnapshot` values from
their own wire format and map them to these storage operations.

## Adapters

The native HTTP/3 transport is `portal-board-server`; the reference composition
is `portal-board-reference`:

```powershell
cargo run -p portal-board-reference -- 0.0.0.0:4646 .\target\portal-board\server.der
```

The Cloudflare Durable Objects adapter is documented in
[`cloudflare/README.md`](cloudflare/README.md). Hosted deployments adapt the
same storage operations to their own transport and wire format.

## Free Cloudflare deployment

For the self-hosted edge deployment used by Portal, see
[`cloudflare/README.md`](cloudflare/README.md). It deploys one Worker with
Durable Objects; users do not provision or manage a board server fleet.