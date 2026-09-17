# linuximage

This repository develops Portal: a Rust library for moving authenticated
rendezvous through an opaque board and establishing a direct QUIC/HTTP/3
session between Portal instances.

The repository owns the shared library, composition tooling, host-side
transport proof, and board service. The private `portal-rescue` repository owns
the boot runtime and image packaging that consume these interfaces.

## Architecture

Portal is one live object with one business surface. A Portal instance watches the board, recognizes a negotiation addressed to it, establishes a tunnel, communicates through the active protocol, and posts board movement when it wants to wake a peer.

Host-side adapters provide the current executable proof for the same Portal
object:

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

The board and tunnel are adapters around one library boundary. The private
`portal-rescue` repository owns deployment-specific boot behavior.

### Core objects

- **`Portal`**: the flat public application object and live protocol participant.
- **`BoardProfile`**: the fixed set of 16 known board endpoint identities; the USB composition freezes the corresponding server list and trust names.
- **`BoardEndpoint`**: one identity in the board profile.
- **`BoardEndpointService`**: the canonical per-endpoint service with 16 server-selected opaque packet slots. `post` replaces one slot; `read` returns the occupied-slot snapshot.
- **`BoardPacket`**: opaque material stored in one slot at one board endpoint.
- **`ProtocolPayload`**: protocol material before or after board encoding.
- **`BoardMovement`**: a completed board movement that can advance the conversation.
- **`WakeNegotiation`**: reconstructed board meaning that provides tunnel negotiation context.
- **`RendezvousContext`**: validated address, server name, and trust material for a tunnel attempt.
- **`TunnelHandshake`**: the phase that consumes rendezvous context and advances into the direct transport.
- **`RescueSession`**: the established interaction context carried by the tunnel.
- **`ProtocolProfile`**: the generic conversation definition spanning board movement, wake negotiation, tunnel handshake, and rescue session.
- **`ProtocolHint`**: the small handshake identity/version offer that binds both instances to a compiled consumer profile.

The phases consume one another:

```text
BoardMovement
	-> WakeNegotiation
	-> TunnelHandshake
	-> RescueSession
```

Private state, validated constructors, and consuming transitions keep invalid phase combinations out of the public surface.

After the tunnel handshake, the hint binds a consumer-owned typed session. Both Portal instances contain the message types and protocol implementation; the handshake selects the shared profile.

### Replaceable providers

The objects carry meaning. Providers and adapters carry them through a chosen environment:

- **Board provider** publishes authenticated round packets to all 16 endpoint identities and reads every slot from each endpoint snapshot.
- **Packet codec** converts protocol payloads into authenticated board packets and back.
- **Replica quorum** matches unordered contiguous authenticated round blocks to distinct endpoint identities and retains per-endpoint read frontiers.
- **Tunnel adapter** carries the negotiated context through QUIC.
- **HTTP/3 adapter** carries request and response streams over QUIC.
- **Protocol adapter** maps a profile onto application messages.
- **Runtime adapter** supplies host sockets, clock, entropy, filesystem, and local capabilities.

The verified composition is the runtime authority consumed by host adapters. Diagnostics may inspect an anonymous board, but they do not construct a tunnel configuration or choose a quorum.

## Protocol conversation

The current library shape is one conversation carried by successive planes:

```text
Board movement
	-> Wake negotiation
	-> Tunnel handshake
	-> Rescue session
```

The board is the wake plane. It uses 16 endpoint identities with 16 randomized slots per endpoint:

1. Dispatch each encrypted round to all 16 endpoint identities in parallel; each endpoint chooses one of its 16 slots.
2. Read every endpoint that still lacks the next required round, in parallel, and inspect the complete 16-slot snapshot from each response.
3. Attempt decryption across every returned slot and buffer authenticated candidates regardless of arrival order.
4. Accept an unordered contiguous three-round block only when its rounds can be assigned to distinct endpoint identities.
5. Advance the committed block and re-read endpoints that have not yet contributed a useful authenticated candidate to the current block.

The tunnel is the active plane:

```text
QUIC -> HTTP/3 -> gRPC/application profile
```

The board endpoint service is transport-independent. It stores up to 16 opaque slots per endpoint; the Portal client owns authentication, block matching, endpoint quorum, and wake meaning above it.

## Current proof

The repository has two desktop integration levels: a loopback process proof and a host-local routed IPv4 proof. Neither is physical acceptance, but the non-loopback path catches customer-relevant socket-binding and route assumptions that loopback can hide:

- both processes instantiate the shared `portal` library;
- a third process hosts the canonical 16-endpoint by 16-slot board service over HTTP/3;
- one Portal publishes a bounded window of authenticated rounds to every endpoint identity;
- the other Portal reads every occupied slot, assigns unordered contiguous rounds to distinct endpoints, and advances through the authenticated block;
- Quinn establishes QUIC;
- `h3` and `h3-quinn` carry HTTP/3;
- the initial Ping profile uses gRPC framing and trailers;
- an automated process test starts both instances and verifies the response on loopback and a host-local non-loopback address.

Run the board-backed proof from the repository root in three terminals:

```powershell
cargo run -p portal-desktop -- board
cargo run -p portal-desktop -- endpoint --composition .\target\portal-composition
cargo run -p portal-desktop -- operator --composition .\target\portal-composition
```

Run the automated version with:

```powershell
cargo test -p portal-desktop --test two_process -- --nocapture
```

The board service is the current local network proof. It stores up to 16 opaque slots per endpoint; the verified composition, consumer-owned channel codec, and quorum matcher carry channel identity, authentication, and protocol meaning.

## Repository map

- [Specification](spec/README.md) owns the shared protocol, composition, and implementation design.
- [Composition contract](spec/package.md) owns the shared Portal descriptor, entry-point selection, and hash verification boundary.
- [Implementation style](spec/style.md) owns the conventions for valid-state construction and generic boundaries.
- [`portal`](portal/Cargo.toml) is the core Rust library.
- [`portal-desktop`](portal-desktop/README.md) is the current desktop transport proof.
- [`portal-compose`](portal-package/Cargo.toml) mints and verifies contract-bearing Portal descriptors.
- [Portal board](portal-board/README.md) provides the anonymous opaque board surface and Rust reference server.
- [Private rescue image repository](https://github.com/goldenwitch/portal-rescue) owns the musl bootstrap, boot packaging, and physical USB adapter.

## Development baseline

Rust formatting, compiler checks, Clippy, and tests are the acceptance gate for each change:

```powershell
cargo fmt --all -- --check
cargo check --workspace --all-targets
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace --all-targets
```

New work should preserve the flat `Portal` boundary, keep transport and board choices behind providers, and add one focused proof with each new behavior. Tests should name the customer behavior and boundary they validate.

CI runs three validation boundaries on every push and pull request:

- the full Rust format, check, Clippy, and test gate;
- the configured Linux and Windows HTTP/3 integration jobs;
- the Portal board reference test;

Hosted board deployment is an authenticated manual operation against the `portal-board` surface.

The private rescue image repository consumes the shared Portal and desktop crates at a pinned revision. This repository owns the library contract, host-side transport proof, composition tooling, and board service. The rescue repository owns image assembly and physical USB handling.