# Runtime and boot specification

This document owns the executable shape of the rescue tunnel and the boundary between the desktop proof and the eventual bootable endpoint.

## Library boundary

The future Rust repository should make one library crate, `portal`, the architectural unit. Its root is the supported public surface. Internal crates or modules may hold the wake board, protocol, QUIC, HTTP/3, gRPC, crypto, and platform work, but consumers should not depend on those paths directly.

The flat surface is a stability boundary, not a demand that all code live in one file or one physical crate. Desktop binaries and the eventual boot image are thin adapters over `portal`.

## Desktop-first proof

The first consumers are two ordinary Rust desktop processes with distinct roles: operator and endpoint. They exercise the shared library through the separate wake-board and tunnel planes. The first proof is about the lifecycle and transport boundary, not a finished diagnostic product.

The public API should be small enough that the desktop consumers do not need to know which QUIC, HTTP/3, gRPC, crypto, or async implementation was selected.

## musl target

The rescue endpoint targets `x86_64-unknown-linux-musl` first. The same library contract should compile for the target, with platform-specific boot and network adapters kept outside the consumer-facing surface.

The exact dependency, runtime, entropy, time, filesystem, and static-link choices remain open until the transport and library research is complete.

## GRUB and rescue boot

GRUB eventually loads a rescue kernel and initramfs. The rescue library starts after userspace and networking exist; GRUB is not expected to carry the tunnel implementation.

The boot image, network configuration, artifact signing, hardware scope, and persistent diagnostic policy are intentionally left as later design work.

## Diagnostic boundary

The first library proof does not decide the full troubleshooting surface. Read-only diagnostics, repair preparation, mutation, reboot, authorization, and audit behavior will be added after the wake and tunnel boundary is stable.