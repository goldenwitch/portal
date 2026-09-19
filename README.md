# Portal

Portal is a protocol and library for establishing point to point tunnels anonymously.

The repository owns the Portal product runtime and board service.[^mint][^rescue]

The Portal library targets both hosted and bare-metal execution. The
[platform boundary](spec/trust.md#platform-boundary) separates its protocol and
verification contracts from the downstream rescue kernel's platform services.

## Quickstart

The v2 setup uses a provisioned trust profile and a selected channel grant.
The endpoint and operator use profiles minted from the same root:

```rust
use std::{net::SocketAddr, sync::Arc};

use portal::{
	BoardConfig, BoardRendezvousProvider, ChannelGrant, OperatorPolicy, PeerPolicy,
	PortalChannel, PortalListener, PortalSession, RendezvousContext,
};
use portal::trust::mint::{mint_portal, mint_root};

async fn example() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
	let root = mint_root()?;
	let endpoint = mint_portal(&root)?;
	let operator = mint_portal(&root)?;

	let grant = ChannelGrant::new(
		"target-a",
		"portal.wake.v1",
		[0x11; 32],
		1,
		operator.identity_digest(),
		endpoint.identity_digest(),
	)?;
	let selector = grant.selector_for_policy();
	let endpoint_policy = PeerPolicy::new(
		"endpoint.test",
		endpoint.identity_digest(),
		endpoint.discovery_encryption_public_key(),
		endpoint.discovery_verification_public_key(),
		vec![selector.clone()],
	)?;
	let operator_policy = OperatorPolicy::new(
		operator.identity_digest(),
		"operator.test",
		operator.discovery_encryption_public_key(),
		operator.discovery_verification_public_key(),
		vec![selector.clone()],
	)?;
	let endpoint_profile = endpoint
		.profile_builder("endpoint.test")?
		.clock(Arc::new(portal::SystemClock))
		.peer_policy(endpoint_policy.clone())
		.operator_policy(operator_policy.clone())
		.channel_grant(grant.clone())
		.build()?;
	let operator_profile = operator
		.profile_builder("operator.test")?
		.clock(Arc::new(portal::SystemClock))
		.peer_policy(endpoint_policy)
		.operator_policy(operator_policy)
		.channel_grant(grant.clone())
		.build()?;

	let board = BoardConfig::well_known_host("boards.example.test")?;
	let mut server = PortalSession::new(
		BoardRendezvousProvider::from_config(&board)?,
		PortalChannel::from_grant(&grant),
		endpoint_profile.clone(),
		selector.clone(),
	)?;
	let mut client = PortalSession::new(
		BoardRendezvousProvider::from_config(&board)?,
		PortalChannel::from_grant(&grant),
		operator_profile,
		selector,
	)?;
	let rendezvous = RendezvousContext::new("127.0.0.1:4545", "endpoint.test")?;
	let listener = PortalListener::bind(
		endpoint_profile,
		"endpoint.test",
		SocketAddr::from(([127, 0, 0, 1], 4545)),
	)?;

	let endpoint_side = async {
		server.announce(rendezvous).await?;
		let incoming = listener.accept().await?;
		server.accept(incoming).await?;
		Ok::<(), Box<dyn std::error::Error + Send + Sync>>(())
	};
	let operator_side = async {
		client.discover().await?;
		client.connect().await?;
		Ok::<(), Box<dyn std::error::Error + Send + Sync>>(())
	};
	tokio::try_join!(endpoint_side, operator_side)?;
	Ok(())
}
```

The endpoint side announces its `RendezvousContext` and accepts through the
`PortalListener`; the operator side discovers and connects. The board carries
only opaque encrypted rendezvous packets. After `connect`, the session uses
the direct QUIC/HTTP/3 tunnel; the board is no longer in the data path.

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

The Rust workspace acceptance gate runs formatting, compiler checks, Clippy,
and the full test suite:

```powershell
cargo fmt --all -- --check
cargo check --workspace --all-targets
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace --all-targets
```

CI also runs the board/tunnel scenario in a separate job with output
captured, for focused diagnostics on a check the workspace gate already
covers:

```powershell
cargo test -p portal-board-server --lib portal_discovers_and_tunnels_through_the_well_known_board -- --nocapture
```

[^mint]: [`portal-mint`](https://github.com/goldenwitch/portal-mint) owns composition tooling and contract minting.
[^rescue]: [`portal-rescue`](https://github.com/goldenwitch/portal-rescue) owns deployment, boot, and device effects.