# Point-to-point rescue tunnel

Status: sparse draft specification. Date: 2026-09-11.

This directory is the design authority for the next effort. It describes a general rescue tunnel that boots on a remote machine through a GRUB-managed rescue environment and lets an operator troubleshoot that machine point to point.

## Goal

The system has two roles:

- **Operator**: a desktop application that deliberately requests a rescue session and presents diagnostics and controlled actions.
- **Rescue endpoint**: a minimal environment on the machine being repaired. It boots through GRUB, starts a Rust agent in a musl-based userspace, and remains quiet until authenticated wake traffic proves that an operator is addressing it.

The initial implementation is desktop to desktop in Rust. That prototype must prove the transport, wake gate, session authorization, and gRPC API before the bootable endpoint is attempted.

## Design commitments

1. **Rust first.** The operator and endpoint prototype share one library contract. The desktop prototype is the first executable proof.
2. **Library-first flat surface.** Core rescue behavior ships as one Rust library crate named `portal`. Consumers use a small root-level API, with implementation modules supporting it behind the boundary. Desktop and boot executables are thin adapters.
3. **Transport priority.** The priority order is QUIC, then HTTP/3, then gRPC. We research and prove the stack before compromising it. If a temporary compromise is necessary, gRPC is the first layer to give up; QUIC and HTTP/3 are preserved.
4. **Separate wake and tunnel planes.** The wake is found through a shared, encrypted, anonymously accessible posting board. The board carries rendezvous movement; the tunnel carries the rescue session.
5. **Movement signal.** Board movement expresses nodes moving through a rendezvous. The storage and wire shape will grow from that signal.
6. **musl target.** The rescue endpoint is built for `x86_64-unknown-linux-musl` first. Additional architectures are later work.
7. **Point to point.** The first network shape is a direct point-to-point path. Relay, discovery, and broader network layers follow the chosen reachability scope.

The wake trust model is an open choice among a PSK, a signature, or a combination. Wake recognition advances rendezvous; tunnel authorization governs session access.

## System boundary

The boot chain and network service are separate layers:

1. A node observes the shared wake board while preserving anonymous board observation.
2. A valid wake gives the operator and endpoint enough information to attempt a separate tunnel.
3. GRUB loads the future rescue kernel and initramfs; the userspace layer carries the tunnel.
4. The musl userspace brings up a network interface and starts the tunnel library.
5. The tunnel is established with QUIC, then HTTP/3, with gRPC as the preferred application layer.

The library is the architectural unit. The desktop and boot images may package different binaries and platform adapters, but they must exercise the same library state machine and public contract.

## Normative documents

- [`protocol.md`](protocol.md) owns the wake state machine, cryptographic envelope, QUIC session boundary, and gRPC transport requirements.
- [`runtime.md`](runtime.md) owns process boundaries, musl and boot constraints, and the first desktop executable shape.
- [`security.md`](security.md) owns the threat model, abuse limits, and security acceptance evidence.
- [`roadmap.md`](roadmap.md) owns staged implementation order and proof criteria.

## Unresolved decisions

The following are deliberately open rather than silently guessed:

- What the shared board is, how it moves, and what a wake contains.
- How the wake is recognized while the board remains a rendezvous surface.
- Which Rust QUIC, HTTP/3, and gRPC libraries actually satisfy the priority order on desktop and musl.
- How the wake credential and tunnel identity are provisioned and separated.
- What first network and boot scope is supported.
- What diagnostic and repair surface belongs in the first consumer experience.

Each decision becomes binding only when its acceptance evidence is recorded in this directory or in the future implementation repository.