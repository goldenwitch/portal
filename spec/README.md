# Point-to-point rescue tunnel

Status: draft specification. Date: 2026-09-11.

This directory is the design authority for the next effort. It describes a general rescue tunnel that boots on a remote machine through a GRUB-managed rescue environment and lets an operator troubleshoot that machine point to point.

## Goal

The system has two roles:

- **Operator**: a desktop application that deliberately requests a rescue session and presents diagnostics and controlled actions.
- **Rescue endpoint**: a minimal environment on the machine being repaired. It boots through GRUB, starts a Rust agent in a musl-based userspace, and remains quiet until authenticated wake traffic proves that an operator is addressing it.

The initial implementation is desktop to desktop in Rust. That prototype must prove the transport, wake gate, session authorization, and gRPC API before the bootable endpoint is attempted.

## Design commitments

1. **Rust first.** The operator and endpoint prototype share Rust protocol types and test vectors. The desktop prototype is the first executable proof.
2. **musl target.** The rescue endpoint is built for `x86_64-unknown-linux-musl` first. The target must not acquire an accidental glibc dependency; additional architectures are later work.
3. **QUIC transport.** The active session uses QUIC with TLS 1.3 semantics. A TCP fallback is not part of the rescue protocol.
4. **gRPC API.** Application operations use a standards-compatible gRPC mapping over the chosen QUIC/HTTP/3 stack. A custom protobuf protocol over arbitrary QUIC streams does not satisfy this requirement.
5. **Passive wake.** Before activation, the endpoint receives and cheaply filters wake datagrams but sends no response and creates no active rescue session. A single correctly formed packet is insufficient.
6. **PSK-authenticated continual proof.** The endpoint activates only after a configured streak of fresh frames decrypts with the pre-shared wake key and produces an admissible inner wake record. Invalid, stale, replayed, or interrupted traffic does not activate it.
7. **Explicit authorization.** Passing the wake gate proves possession of the wake secret. It does not, by itself, authorize arbitrary commands or filesystem changes.
8. **Point to point.** Relays, public discovery, and a general VPN are outside the first system boundary.

The phrase "signed traffic" in the original direction is represented in the first protocol version by PSK-based authenticated encryption. An AEAD authentication tag proves possession of the PSK but is not a public-key digital signature. If non-repudiable signatures are required, that is a separate protocol decision and key type.

## System boundary

The boot chain and network service are separate layers:

1. GRUB loads the signed rescue kernel and initramfs. GRUB itself is not expected to speak QUIC.
2. The musl userspace brings up a network interface and starts the rescue agent.
3. The rescue agent listens passively for authenticated wake frames.
4. Only after the wake gate succeeds does it accept an active QUIC session.
5. The active session exposes the smallest gRPC surface needed for read-only diagnosis before any mutating operation is considered.

## Normative documents

- [`protocol.md`](protocol.md) owns the wake state machine, cryptographic envelope, QUIC session boundary, and gRPC transport requirements.
- [`runtime.md`](runtime.md) owns process boundaries, musl and boot constraints, and the first desktop executable shape.
- [`security.md`](security.md) owns the threat model, abuse limits, and security acceptance evidence.
- [`roadmap.md`](roadmap.md) owns staged implementation order and proof criteria.

## Unresolved decisions

The following are deliberately open rather than silently guessed:

- Which Rust QUIC and gRPC/HTTP/3 libraries can provide real gRPC semantics over QUIC on both desktop and musl targets.
- The wake cadence, required valid-frame count, activation window, and resource budget.
- PSK provisioning, rotation, revocation, and recovery when the endpoint is offline.
- DHCP versus static network configuration in the rescue initramfs.
- The boot-artifact signing and Secure Boot story.
- Which diagnostics are safe to expose before a human approves a mutating action.

Each decision becomes binding only when its acceptance evidence is recorded in this directory or in the future implementation repository.