# Portal

Portal is a protocol and library for establishing point to point tunnels
through a Dropspot community that learns nothing about who is talking or what
they say. Each Dropspot is credential-free opaque storage: it sees network
metadata, never identities, channels, or bootstrap content.

The repository owns the Portal product runtime and Dropspot community service.[^mint][^rescue]

The Portal protocol and verification contracts are independent of a particular
runtime. A platform implementation supplies execution and timers, QUIC,
networking, secure entropy, and a clock through its adapters. The
[platform boundary](spec/trust.md#platform-boundary) describes this contract.

## Quickstart

### Mint a community

Create the single TOML community document, fill in the unresolved settings,
and validate or mint it:

```powershell
cargo run -p portal-community-cli -- init community.toml
cargo run -p portal-community-cli -- validate community.toml
cargo run -p portal-community-cli -- mint community.toml
```

The initializer labels reference values and leaves unresolved decisions blank.
Minting validates and marks the document locally; it does not publish or
authenticate the manifest.

### Open a tunnel

The v2 setup uses a provisioned trust profile and a selected channel grant.
The endpoint and operator use profiles minted from the same root:

```rust
use std::{net::SocketAddr, sync::Arc};

use portal::{
	DropspotCommunityConfig, DropspotRendezvousProvider, ChannelGrant, OperatorPolicy, PeerPolicy,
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

	let community = DropspotCommunityConfig::well_known_host("community.example.test")?;
	let mut server = PortalSession::new(
		DropspotRendezvousProvider::from_config(&community, endpoint_profile.clone())?,
		PortalChannel::from_grant(&grant),
		endpoint_profile.clone(),
		selector.clone(),
	)?;
	let mut client = PortalSession::new(
		DropspotRendezvousProvider::from_config(&community, operator_profile.clone())?,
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
peer handoff and connects with it. The Dropspot community carries
only opaque encrypted rendezvous packets. After `connect`, the session uses
the direct QUIC/HTTP/3 tunnel; the Dropspot community is no longer in the data
path.

## Architecture

`PortalSession` is the runtime facade. A session announces its rendezvous to
the Dropspot community, discovers a peer's rendezvous from it, and then opens or accepts a
direct tunnel; after that the Dropspot community is out of the data path and the host
application speaks its own protocol over the tunnel's HTTP/3 request streams.
Dropspot community and tunnel use one network stack: QUIC with HTTP/3.

```mermaid
flowchart LR
	D[Host runtime] --> P1[PortalSession]
	M[Peer runtime] --> P2[PortalSession]
	P1 <-->|QUIC/HTTP/3| D[Opaque Dropspot community]
	P2 <-->|QUIC/HTTP/3| D
	P1 <-->|QUIC/HTTP/3 tunnel| P2
	P1 --> A1[Host application protocol]
	P2 --> A2[Host application protocol]
```

The Dropspot community and tunnel are product behavior in the `portal` library. The
application protocol carried over the tunnel belongs to the host; a future
contract layer will let the community restrict discovery to peers that implement a
desired contract.

## Repository map

- [Specification index](spec/index.md) is the entry point for the Portal
	contracts, canonical vocabulary, and remediation plan.
- [`portal`](portal/Cargo.toml) is the core Rust library.
- [`portal`](portal/Cargo.toml) owns the opaque Dropspot community model and
	discovery behavior; [`portal-dropspot-server`](portal-dropspot-server/README.md)
	serves the well-known Dropspot community.

## Development

The Rust workspace acceptance gate runs formatting, compiler checks, Clippy,
and the full test suite:

```powershell
cargo fmt --all -- --check
cargo check --workspace --all-targets
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace --all-targets
```

CI also runs the Dropspot/tunnel scenarios through 16 standalone reference
processes in a separate job:

```powershell
cargo test -p portal-dropspot-reference --test community_e2e -- --nocapture
```

The protocol benchmark command reports measured timings for discovery
seal/open, quorum selection, Dropspot snapshot framing, and trust proof
construction:

```powershell
cargo bench -p portal --bench protocol -- --output-format bencher
```

The loopback Dropspot-to-tunnel journey reports its measured timing and writes the
E2E swimlane artifacts:

```powershell
cargo bench -p portal-dropspot-reference --bench journey -- dropspot_to_tunnel_journey --output-format bencher
```

[^mint]: [`portal-mint`](https://github.com/goldenwitch/portal-mint) owns composition tooling and contract minting.
[^rescue]: [`portal-rescue`](https://github.com/goldenwitch/portal-rescue) owns deployment, boot, and device effects.