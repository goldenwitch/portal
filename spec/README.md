# Point-to-point rescue tunnel

Status: sparse draft specification. Date: 2026-09-11.

This directory is the design authority for the shared Portal library, protocol, composition, and host-side proof. Deployment-specific rescue runtime and image contracts live in the private [portal-rescue repository](https://github.com/goldenwitch/portal-rescue).

## Goal

The system has two deployment contexts for the same Portal object:

- **Desktop bootstrap**: a desktop environment that starts a live Portal instance and presents diagnostics and controlled actions.
- **Rescue bootstrap**: a minimal environment on the machine being repaired. It boots through GRUB, starts a live Portal instance in a musl-based userspace, and participates in the same board and tunnel conversation.

The initial implementation is desktop to desktop in Rust. The roadmap points toward one direct experience: flash a USB with the rescue side, boot it on the machine under repair, start the desktop side, and let the two sides find one another through the board and tunnel.

## Design commitments

1. **Rust first.** Every Portal instance shares one library contract. The desktop prototype is the first executable proof.
2. **Library-first flat surface.** Core rescue behavior ships as one Rust library crate named `portal`. Consumers use a small root-level API, with implementation modules supporting it behind the boundary. Desktop and boot executables are thin adapters.
3. **Transport priority.** The priority order is QUIC, then HTTP/3, then gRPC. We research and prove the stack before compromising it. If a temporary compromise is necessary, gRPC is the first layer to give up; QUIC and HTTP/3 are preserved.
4. **Separate wake and tunnel planes.** A Portal instance finds a peer through a shared, encrypted, anonymously accessible posting board. The board carries rendezvous movement; the tunnel carries the rescue session.
5. **Replicated wake.** The initial board profile names 16 endpoint identities, each with 16 randomized packet slots. A writer dispatches a bounded window of encrypted rounds to every endpoint; each endpoint chooses a slot. A reader tracks useful authenticated candidates per endpoint, inspects every returned slot, buffers candidates across reads, and accepts an unordered contiguous three-round block when distinct endpoint identities can cover every round. Multiple encrypted channels coexist on the board, and the authenticated block yields wake and tunnel-handshake state.
6. **Protocol genericity.** The initial rescue interaction protocol is one profile over a reusable protocol boundary. The board and tunnel carry protocol interactions; `portal` hosts the profile behind its flat surface.
7. **Composed reachability.** The known board endpoint set is part of one hash-verified Portal composition that desktop, rescue, and minimal entry points can select consistently.
8. **musl target.** The rescue endpoint is built for `x86_64-unknown-linux-musl` first. Additional architectures follow as the rescue repository expands its target set.
9. **Point to point.** The first tunnel shape is a direct point-to-point path. Relay, discovery, and broader network layers follow the chosen reachability scope.

The wake trust model is an open choice among a PSK, a signature, or a combination. Wake recognition advances rendezvous; tunnel authorization governs session access.

## System boundary

The boot chain and network service are separate layers:

1. The rescue artifact carries the musl library and its known board endpoint set.
2. The booted node reads all endpoint snapshots concurrently, retains useful candidates from each endpoint, and accepts a verified distinct-endpoint assignment for the relevant authenticated block and tunnel handshake.
3. The desktop bootstrap posts the corresponding board movement and watches the same set.
4. The wake gives the two Portal instances a shared handshake context and enough rendezvous information to attempt a separate tunnel.
5. GRUB loads the selected rescue kernel and initramfs; the userspace layer carries the tunnel.
6. The initial interaction protocol describes the conversation across the wake and tunnel.
7. The tunnel is established with QUIC, then HTTP/3, with gRPC as the preferred application layer.

The library is the architectural unit. The desktop and boot images may package different binaries and platform adapters, but they must exercise the same library state machine and public contract.

## Normative documents

- [Private rescue protocol](https://github.com/goldenwitch/portal-rescue/blob/main/spec/protocol.md) owns the deployment conversation, actions, and acceptance sequence.
- [`package.md`](package.md) owns the composition descriptor, entry-point selection, and hash verification contract.
- [`contract.md`](contract.md) owns the current canonical contract manifest and digest boundary.
- [Private rescue-image contracts](https://github.com/goldenwitch/portal-rescue/tree/main/spec) own staged boot implementation and image validation.
- [`style.md`](style.md) owns the implementation conventions that reduce invalid states and keep genericity visible.

## Open decisions

The following decisions remain explicit:

- How the endpoint set is hosted, versioned, and updated alongside rescue artifacts.
- How the wake is recognized while the board remains a rendezvous surface.
- Which Rust QUIC, HTTP/3, and gRPC libraries actually satisfy the priority order on desktop and musl.
- How the wake credential and tunnel identity are provisioned and separated.
- Which dimensions of the interaction protocol are generic: message vocabulary, state transitions, capabilities, encoding, or transport binding.
- What first network and boot scope is supported.
- What diagnostic and repair surface belongs in the first consumer experience.

Each decision becomes binding when its acceptance evidence is recorded in this directory or in the private rescue repository.