# Runtime and boot specification

This document owns the executable shape of the rescue tunnel and the boundary between the desktop proof and the eventual bootable endpoint.

## Library boundary

The future Rust repository should make one library crate, `portal`, the architectural unit. Its root is the supported public surface. Internal crates or modules hold the wake board, protocol, QUIC, HTTP/3, gRPC, crypto, and platform work behind that surface.

The flat surface is a stability boundary that permits the implementation to grow across files or internal crates. Desktop binaries and the eventual boot image are thin adapters over `portal`.

## Protocol boundary

`portal` treats the interaction protocol as a point of genericity. A protocol profile describes the conversation between Portal instances; board, wake, QUIC, HTTP/3, and gRPC adapters carry that profile through their respective layers.

The first rescue profile gives the library an executable conversation across board movement, wake negotiation, tunnel handshake, and rescue session phases. The reusable boundary lets later profiles share the same board and tunnel machinery while varying interaction meaning.

Rendezvous providers produce the validated context consumed by those phases. The desktop proof now uses the board service provider; a loopback provider remains as the smallest local fixture.

The Portal handshake carries a small protocol hint. The consumer supplies the compiled protocol profile and binds a typed session after the tunnel is established; desktop and musl carry the same message types and protocol implementation.

## Desktop-first proof

The first consumers are two ordinary Rust desktop processes running the same Portal object. They exercise the shared library through the separate wake-board and tunnel planes. The first proof establishes the lifecycle and transport boundary; diagnostic layers follow it.

The public API names Portal lifecycle, protocol profiles, and rescue behavior while the selected QUIC, HTTP/3, gRPC, crypto, and async implementation stays behind it.

The desktop bootstrap participates in the same 16-endpoint board profile as the rescue bootstrap. Its first visible success is the complete movement: desktop post, rescue-side reconstruction, wake negotiation, and tunnel attempt.

## musl target

The rescue endpoint targets `x86_64-unknown-linux-musl` first. The same library contract should compile for the target, with platform-specific boot and network adapters kept outside the consumer-facing surface.

Transport and library research selects the dependency, runtime, entropy, time, filesystem, and static-link choices for the musl target.

The rescue artifact packages the musl library beside the known board endpoint set and its board profile. The booted side therefore carries the initial call-home path as part of the same flashable unit.

## GRUB and rescue boot

GRUB eventually loads a rescue kernel and initramfs. After userspace and networking exist, the rescue library carries the tunnel implementation.

The boot image, network configuration, artifact signing, hardware scope, and persistent diagnostic policy are intentionally left as later design work.

The top staircase exercise is concrete: flash the rescue artifact to a USB drive, boot the machine under repair, start the desktop portal, and observe the board-side handshake negotiate the board-to-tunnel connection.

## Diagnostic boundary

The first library proof establishes the wake and tunnel boundary. Read-only diagnostics, repair preparation, mutation, reboot, authorization, and audit behavior form the next troubleshooting layers.