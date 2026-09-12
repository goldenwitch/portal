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
2. **Library-first flat surface.** Core rescue behavior ships as one Rust library crate named `portal`. Consumers use a small root-level API; implementation modules remain private. Desktop and boot executables are thin adapters.
3. **Transport priority.** The priority order is QUIC, then HTTP/3, then gRPC. We research and prove the stack before compromising it. If a temporary compromise is necessary, gRPC is the first layer to give up; QUIC and HTTP/3 are preserved.
4. **Separate wake and tunnel planes.** The wake is found through a shared, encrypted, anonymously accessible posting board. The board is a rendezvous surface, not the rescue tunnel.
5. **Movement signal.** The board is intended to move only when nodes are moving through a rendezvous. This is a design intent, not yet a wire or storage mechanism.
6. **musl target.** The rescue endpoint is built for `x86_64-unknown-linux-musl` first. Additional architectures are later work.
7. **Point to point.** Relays, public discovery, and a general VPN are outside the first system boundary unless the network scope proves that they are required.

The wake trust model, including whether it uses a PSK, a signature, or both, remains open. Wake possession and tunnel authorization are separate decisions.

## System boundary

The boot chain and network service are separate layers:

1. A node observes the shared wake board without requiring an anonymous board observer to know its identity.
2. A valid wake gives the operator and endpoint enough information to attempt a separate tunnel.
3. GRUB loads the future rescue kernel and initramfs. GRUB itself is not expected to speak QUIC.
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
- How the wake is recognized without turning the board into the tunnel.
- Which Rust QUIC, HTTP/3, and gRPC libraries actually satisfy the priority order on desktop and musl.
- How the wake credential and tunnel identity are provisioned and separated.
- What first network and boot scope is supported.
- What diagnostic and repair surface belongs in the first consumer experience.

Each decision becomes binding only when its acceptance evidence is recorded in this directory or in the future implementation repository.