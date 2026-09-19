# Portal

Portal is a protocol and library for establishing point to point tunnels anonymously.

The repository owns the Portal product runtime and board service.[^mint][^rescue]

The Portal library targets both hosted and bare-metal execution. The
[platform boundary](spec/trust.md#platform-boundary) separates its protocol and
verification contracts from the downstream rescue kernel's platform services.

## Quickstart

Create one session with the shared channel and a discovery provider for the
well-known board host:

```rust
use portal::{
	BoardConfig, BoardRendezvousProvider, PortalChannel, PortalSession,
};

let board = BoardConfig::well_known_host("boards.example.test")?;
let discovery = BoardRendezvousProvider::from_config(&board)?;
let channel = PortalChannel::new("target-a", "portal.wake.v1", [0x11; 32], 3)?;
let mut session = PortalSession::new(discovery, channel);
```

On the announcing peer, publish its direct rendezvous:

```rust
session.announce(local_rendezvous).await?;
```

On the connecting peer, discover the peer and open the direct tunnel:

```rust
let peer = session.discover().await?;
session.connect().await?;

// Build authenticated requests and send them through the active session.
session.close().await?;
```

The board carries only opaque encrypted rendezvous packets. After `connect`,
the session uses the direct QUIC/HTTP/3 tunnel; the board is no longer in the
data path.

## Architecture

Portal is one live object with one business surface. A Portal instance watches
the board, recognizes an addressed wake, establishes a tunnel, communicates
through the active protocol, and posts board movement when it wants to wake a
peer.

```mermaid
flowchart LR
	D[Host runtime] --> P1[Portal instance]
	M[Peer runtime] --> P2[Portal instance]
	P1 <--> B[Opaque board]
	P2 <--> B
	P1 <-->|negotiated tunnel| P2
	P1 --> Q[QUIC]
	P2 --> Q
	Q --> H[HTTP/3]
	H --> G[gRPC and protocol profile]
```

The board and tunnel are product behavior in the `portal` library.

## Repository map

- [Specification index](spec/index.md) is the entry point for the Portal
	contracts, canonical vocabulary, and remediation plan.
- [`portal`](portal/Cargo.toml) is the core Rust library.
- [`portal`](portal/Cargo.toml) owns the anonymous opaque board model and
  discovery behavior; [`portal-board-server`](portal-board-server/README.md)
  serves the well-known board set.

## Development

Rust formatting, compiler checks, Clippy, and tests are the acceptance gate for each change:

```powershell
cargo fmt --all -- --check
cargo check --workspace --all-targets
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace --all-targets
cargo test -p portal-board-server --lib portal_discovers_and_tunnels_through_the_well_known_board -- --nocapture
```

[^mint]: [`portal-mint`](https://github.com/goldenwitch/portal-mint) owns composition tooling and contract minting.
[^rescue]: [`portal-rescue`](https://github.com/goldenwitch/portal-rescue) owns deployment, boot, and device effects.