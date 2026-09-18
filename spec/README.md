# Portal architecture

Status: active design index.

This directory documents the shared Portal product: its library boundary,
board rendezvous, tunnel transport, protocol profile, composition contract,
and implementation rules. Consumer runtimes and platform effects belong in
their owning repositories.

## Goal

Portal gives two compatible instances one product path from anonymous
rendezvous to an authenticated direct session. A Portal instance publishes
board movement, recognizes an addressed wake, establishes a tunnel, and binds
the resulting session to a compiled protocol profile.

## Design commitments

1. **Rust first.** Every Portal instance shares one library contract. The Portal library is the executable product boundary.
2. **Library-first flat surface.** Product transport and protocol behavior ship as one Rust library crate named `portal`. Consumers use a small root-level API, with implementation modules supporting it behind the boundary. Deployment binaries are thin adapters for effects and lifecycle.
3. **Transport priority.** The priority order is QUIC, then HTTP/3, then gRPC. We research and prove the stack before compromising it. If a temporary compromise is necessary, gRPC is the first layer to give up; QUIC and HTTP/3 are preserved.
4. **Separate wake and tunnel planes.** A Portal instance finds a peer through a shared, encrypted, anonymously accessible posting board. The board carries rendezvous movement; the tunnel carries the active Portal session.
5. **Replicated wake.** The initial board profile names 16 endpoint identities, each with 16 randomized packet slots. A writer dispatches a bounded window of encrypted rounds to every endpoint; each endpoint chooses a slot. A reader tracks useful authenticated candidates per endpoint, inspects every returned slot, buffers candidates across reads, and accepts an unordered contiguous three-round block when distinct endpoint identities can cover every round. Multiple encrypted channels coexist on the board, and the authenticated block yields wake and tunnel-handshake state.
6. **Protocol genericity.** The initial interaction protocol is one profile over a reusable protocol boundary. The board and tunnel carry protocol interactions; `portal` hosts the profile behind its flat surface.
7. **Composed reachability.** The known board endpoint set is part of one hash-verified Portal composition that compatible entry points can select consistently.
8. **Point to point.** The first tunnel shape is a direct point-to-point path. Relay, discovery, and broader network layers follow the chosen reachability scope.

The wake trust model is an open choice among a PSK, a signature, or a combination. Wake recognition advances rendezvous; tunnel authorization governs session access.

## Ownership intent

`portal` is the Portal product boundary. It owns the authenticated board
transport, quorum and polling policy, QUIC/TLS setup, HTTP/3 session lifecycle,
time agreement, and action-window admission. These behaviors are shared by
Portal consumers and must not be reimplemented in a consumer crate.

`portal-board` owns only the anonymous opaque storage surface. It does not own
Portal authentication, quorum, rendezvous meaning, or tunnel behavior.

`portal-mint` owns composition: it mints the manifest, canonical contract
digest, detached hash, and named execution entry points consumed by runtimes.

Consumer runtimes own environment effects and lifecycle. Platform integration,
filesystem effects, process supervision, and device operations stay outside
the shared Portal product library.

The boundary is proven by the crate graph and the live path: `portal` contains
the board and tunnel implementation, consumers use those APIs, and platform
actions remain outside the shared product library.

The cross-repository dependency is deliberately release-coupled. Portal must
be published first with the transport and tunnel APIs; `portal-mint` pins that
Portal revision, and consumer repositories pin both Portal and `portal-mint`.
Each consumer advances its git pins and lockfile to published revisions. A
local Cargo patch is development tooling, not a runtime dependency.

## Public facade

The stable `portal` root facade contains only shared product contracts:

- rendezvous, channel, board identity, packet, and payload types;
- authenticated quorum matching and continuity state;
- time agreement and action-window admission;
- protocol hints and profile binding;
- product board rendezvous and QUIC/HTTP/3 tunnel sessions.

Implementation modules are private to the crate. The public-surface contract
is compiled by `portal/tests/public_surface.rs`; it must not import consumer
actions, platform effects, or deployment lifecycle.
Portal's tests cover the shared product only. Consumer behavior and consumer
test harnesses belong in their owning repositories.

## Product flow

The product path is a sequence of shared library transitions:

1. A writer publishes authenticated round packets to the configured board endpoints.
2. A reader polls endpoint snapshots, retains useful candidates, and accepts a verified distinct-endpoint contiguous block.
3. The accepted wake yields rendezvous context for a direct tunnel.
4. QUIC establishes the connection and HTTP/3 carries the session streams.
5. The protocol profile binds typed application meaning to the session.

The library is the architectural unit. Consumer binaries may package different
effects and lifecycle code, but they must exercise the same library state
machine and public contract.

## Normative documents

- [Private portal-mint repository](https://github.com/goldenwitch/portal-mint) owns the composition CLI and its standalone package boundary.
- [`package.md`](package.md) owns the composition descriptor, entry-point selection, and hash verification contract.
- [`contract.md`](contract.md) owns the current canonical contract manifest and digest boundary.
- [`style.md`](style.md) owns the implementation conventions that reduce invalid states and keep genericity visible.

## Open decisions

The following decisions remain explicit:

- How the endpoint set is hosted, versioned, and updated alongside consumer artifacts.
- How the wake is recognized while the board remains a rendezvous surface.
- How the wake credential and tunnel identity are provisioned and separated.
- Which dimensions of the interaction protocol are generic: message vocabulary, state transitions, capabilities, encoding, or transport binding.
- What first network scope is supported.

Each decision becomes binding when its acceptance evidence is recorded in this directory or in its owning repository.