# Point-to-point rescue tunnel

Status: sparse draft specification. Date: 2026-09-11.

This directory is the design authority for the next effort. It describes a general rescue tunnel that boots on a remote machine through a GRUB-managed rescue environment and lets an operator troubleshoot that machine point to point. The composition contract also defines how one Portal definition is selected consistently by desktop, rescue, and minimal execution entry points.

## Goal

The system has two deployment contexts for the same Portal object:

- **Desktop bootstrap**: a desktop environment that starts a live Portal instance and presents diagnostics and controlled actions.
- **Rescue bootstrap**: a minimal environment on the machine being repaired. It boots through GRUB, starts a live Portal instance in a musl-based userspace, and participates in the same board and tunnel conversation.

The initial implementation is desktop to desktop in Rust. The staircase points toward one direct experience: flash a USB with the rescue side, boot it on the machine under repair, start the desktop side, and let the two sides find one another through the board and tunnel.

## Design commitments

1. **Rust first.** Every Portal instance shares one library contract. The desktop prototype is the first executable proof.
2. **Library-first flat surface.** Core rescue behavior ships as one Rust library crate named `portal`. Consumers use a small root-level API, with implementation modules supporting it behind the boundary. Desktop and boot executables are thin adapters.
3. **Transport priority.** The priority order is QUIC, then HTTP/3, then gRPC. We research and prove the stack before compromising it. If a temporary compromise is necessary, gRPC is the first layer to give up; QUIC and HTTP/3 are preserved.
4. **Separate wake and tunnel planes.** A Portal instance finds a peer through a shared, encrypted, anonymously accessible posting board. The board carries rendezvous movement; the tunnel carries the rescue session.
5. **Lossy reconstruction.** The initial board profile names 16 known endpoints. A writer posts one encrypted packet to every endpoint; a reader reads the complete set one packet at a time and attempts decryption across it. Multiple encrypted channels coexist on the same endpoint services, and continuous decryption yields wake and tunnel-handshake state only after a configured authenticated streak. Loss handling stays in the channel layer while richer coding grows later.
6. **Protocol genericity.** The initial rescue interaction protocol is one profile over a reusable protocol boundary. The board and tunnel carry protocol interactions; `portal` hosts the profile behind its flat surface.
7. **Composed reachability.** The known board endpoint set is part of one hash-verified Portal composition that desktop, rescue, and minimal entry points can select consistently.
8. **musl target.** The rescue endpoint is built for `x86_64-unknown-linux-musl` first. Additional architectures are later work.
9. **Point to point.** The first tunnel shape is a direct point-to-point path. Relay, discovery, and broader network layers follow the chosen reachability scope.

The wake trust model is an open choice among a PSK, a signature, or a combination. Wake recognition advances rendezvous; tunnel authorization governs session access.

## System boundary

The boot chain and network service are separate layers:

1. The rescue artifact carries the musl library and its known board endpoint set.
2. The booted node reads the board set one endpoint at a time and reconstructs a relevant wake plus the negotiation state for the tunnel handshake.
3. The desktop bootstrap posts the corresponding board movement and watches the same set.
4. The wake gives the two Portal instances a shared handshake context and enough rendezvous information to attempt a separate tunnel.
5. GRUB loads the future rescue kernel and initramfs; the userspace layer carries the tunnel.
6. The initial interaction protocol describes the conversation across the wake and tunnel.
7. The tunnel is established with QUIC, then HTTP/3, with gRPC as the preferred application layer.

The library is the architectural unit. The desktop and boot images may package different binaries and platform adapters, but they must exercise the same library state machine and public contract.

## Normative documents

- [`protocol.md`](protocol.md) owns the wake state machine, cryptographic envelope, QUIC session boundary, and gRPC transport requirements.
- [`runtime.md`](runtime.md) owns process boundaries, musl and boot constraints, and the first desktop executable shape.
- [`package.md`](package.md) owns the composition descriptor, entry-point selection, and hash verification contract.
- [`security.md`](security.md) owns the threat model, abuse limits, and security acceptance evidence.
- [`roadmap.md`](roadmap.md) owns staged implementation order and proof criteria.
- [`style.md`](style.md) owns the implementation conventions that reduce invalid states and keep genericity visible.
- [`testing.md`](testing.md) owns test independence, customer-preservation claims, and evidence levels.
- [`support-matrix.md`](support-matrix.md) records the executable technology and network-environment validation rows.

## Unresolved decisions

The following are deliberately open rather than silently guessed:

- What reconstruction scheme carries meaning across loss in the 16-endpoint profile.
- How the endpoint set is hosted, versioned, and updated alongside rescue artifacts.
- How the wake is recognized while the board remains a rendezvous surface.
- Which Rust QUIC, HTTP/3, and gRPC libraries actually satisfy the priority order on desktop and musl.
- How the wake credential and tunnel identity are provisioned and separated.
- Which dimensions of the interaction protocol are generic: message vocabulary, state transitions, capabilities, encoding, or transport binding.
- What first network and boot scope is supported.
- What diagnostic and repair surface belongs in the first consumer experience.

Each decision becomes binding only when its acceptance evidence is recorded in this directory or in the future implementation repository.