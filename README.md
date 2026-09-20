# Portal

Portal is a protocol and library for establishing point to point tunnels
through a board that learns nothing about who is talking or what they say.
The board is credential-free opaque storage: it sees network metadata, never
identities, channels, or bootstrap content.

The repository owns the Portal product runtime and board service.[^mint][^rescue]

The Portal library ships hosted adapters today (Tokio, quinn, OS sockets,
system entropy); bare-metal integration is the downstream rescue kernel's
responsibility. The [platform boundary](spec/trust.md#platform-boundary)
separates its protocol and verification contracts from that kernel's platform
services.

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
		BoardRendezvousProvider::from_config(&board, endpoint_profile.clone())?,
		PortalChannel::from_grant(&grant),
		endpoint_profile.clone(),
		selector.clone(),
	)?;
	let mut client = PortalSession::new(
		BoardRendezvousProvider::from_config(&board, operator_profile.clone())?,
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
		let _publication = server.announce(rendezvous).await?;
		let incoming = listener.accept().await?;
		server.accept(incoming).await?;
		Ok::<(), Box<dyn std::error::Error + Send + Sync>>(())
	};
	let operator_side = async {
		let peer = client.discover().await?;
		client.connect(peer).await?;
		Ok::<(), Box<dyn std::error::Error + Send + Sync>>(())
	};
	tokio::try_join!(endpoint_side, operator_side)?;
	Ok(())
}
```

The endpoint side announces its `RendezvousContext`, holding the returned
`PublicationHandle` for as long as it wants to be discoverable, and accepts
through the `PortalListener`; the operator side discovers an authenticated
peer handoff and connects with it. The board carries
only opaque encrypted rendezvous packets. After `connect`, the session uses
the direct QUIC/HTTP/3 tunnel; the board is no longer in the data path.

## Architecture

`PortalSession` is the runtime facade. A session announces its rendezvous to
the board, discovers a peer's rendezvous from it, and then opens or accepts a
direct tunnel; after that the board is out of the data path and the host
application speaks its own protocol over the tunnel's HTTP/3 request streams.
Board and tunnel use one network stack: QUIC with HTTP/3.

```mermaid
flowchart LR
	D[Host runtime] --> P1[PortalSession]
	M[Peer runtime] --> P2[PortalSession]
	P1 <-->|QUIC/HTTP/3| B[Opaque board]
	P2 <-->|QUIC/HTTP/3| B
	P1 <-->|QUIC/HTTP/3 tunnel| P2
	P1 --> A1[Host application protocol]
	P2 --> A2[Host application protocol]
```

The board and tunnel are product behavior in the `portal` library. The
application protocol carried over the tunnel belongs to the host; a future
contract layer will let boards restrict discovery to peers that implement a
desired contract.

## Repository map

- [Specification index](spec/index.md) is the entry point for the Portal
	contracts, canonical vocabulary, and remediation plan.
- [`portal`](portal/Cargo.toml) is the core Rust library.
- [`portal`](portal/Cargo.toml) owns the opaque board model and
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

CI also runs the board/tunnel scenarios through 16 standalone reference
processes in a separate job:

```powershell
cargo test -p portal-board-reference --test fleet_e2e -- --nocapture
```

The protocol benchmark command reports measured timings for discovery
seal/open, quorum selection, board snapshot framing, and trust proof
construction:

```powershell
cargo bench -p portal --bench protocol -- --output-format bencher
```

The loopback board-to-tunnel journey reports its measured timing and writes the
E2E swimlane artifacts:

```powershell
cargo bench -p portal-board-reference --bench journey -- board_to_tunnel_journey --output-format bencher
```

[^mint]: [`portal-mint`](https://github.com/goldenwitch/portal-mint) owns composition tooling and contract minting.
[^rescue]: [`portal-rescue`](https://github.com/goldenwitch/portal-rescue) owns deployment, boot, and device effects.