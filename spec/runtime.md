# Runtime and boot specification

This document owns the executable shape of the rescue tunnel and the boundary between the desktop proof and the eventual bootable endpoint.

## Library boundary

The future Rust repository should make one library crate, `portal`, the architectural unit. Its root is the supported public surface. Internal crates or modules hold the wake board, protocol, QUIC, HTTP/3, gRPC, crypto, and platform work behind that surface.

The flat surface is a stability boundary that permits the implementation to grow across files or internal crates. Desktop binaries and the eventual boot image are thin adapters over `portal`.

## Protocol boundary

`portal` treats the interaction protocol as a point of genericity. A protocol profile describes the conversation between Portal instances; board, wake, QUIC, HTTP/3, and gRPC adapters carry that profile through their respective layers.

The first rescue profile gives the library an executable conversation across board movement, wake negotiation, tunnel handshake, and rescue session phases. The reusable boundary lets later profiles share the same board and tunnel machinery while varying interaction meaning.

The manifest-backed board provider produces the validated context consumed by those phases. Loopback remains a process-test address, not a second runtime rendezvous provider.

The Portal handshake carries a small protocol hint. The consumer supplies the compiled protocol profile and binds a typed session after the tunnel is established; desktop and musl carry the same message types and protocol implementation.

## Desktop-first proof

The first consumers are two ordinary Rust desktop processes running the same Portal object. They exercise the shared library through the separate wake-board and tunnel planes. The first proof establishes the lifecycle and transport boundary; diagnostic layers follow it.

The public API names Portal lifecycle, protocol profiles, and rescue behavior while the selected QUIC, HTTP/3, gRPC, crypto, and async implementation stays behind it.

The desktop bootstrap participates in the same 16-endpoint board profile as the rescue bootstrap. Its first visible success is the complete movement: full-packet publication, replica quorum, wake negotiation, and tunnel attempt.

## musl target

The rescue endpoint targets `x86_64-unknown-linux-musl` first. The same library contract should compile for the target, with platform-specific boot and network adapters kept outside the consumer-facing surface.

Transport and library research selects the dependency, runtime, entropy, time, filesystem, and static-link choices for the musl target.

The rescue artifact packages the musl library beside the known board endpoint set, its board profile, and the Rust supervisor. The booted side therefore carries the initial call-home path and its persistent lifecycle owner as part of the same flashable unit.

The first target adapter is `portal-rescue-endpoint`. It depends on the shared desktop transport adapter, consumes the standard 16-server board profile from the verified composition, publishes full authenticated packet replicas, and exercises the shared wake-to-tunnel-to-profile binding path. Desktop and musl share the Portal phase, frozen channel, fresh nonce, and reciprocal tunnel-proof boundaries; each target may compile its consumer profile locally. The library target build and endpoint target-check are independent of the desktop QUIC and HTTP/3 adapters. A runnable musl executable additionally requires an ELF musl linker in the build environment.

## GRUB and rescue boot

GRUB eventually loads a rescue kernel and initramfs. After userspace and networking exist, the rescue library carries the tunnel implementation.

The R9 boot boundary is a non-destructive tree packager. Given explicit kernel, initramfs, GRUB EFI, musl Portal inputs, and the supervisor, it emits the UEFI fallback path, GRUB menu, boot files, rescue binaries, and a SHA-256 manifest. The selected initramfs mounts the rescue userspace and hands PID 1 to `/portal/portal-rescue-supervisor`; physical disk writing and target hardware validation remain separate acceptance steps.

The first executable boot proof uses a real GPT disk image with a FAT32 EFI System Partition, an Ubuntu virtual kernel, a BusyBox initramfs, GRUB EFI, and QEMU/OVMF. The networked proof hands PID 1 to the Rust supervisor, which brings up DHCP, embeds the frozen composition and board certificate, launches `portal-rescue-endpoint`, and publishes stage promises for initramfs readiness, network readiness, endpoint readiness, network boot proof, and final boot proof. The host runner fulfills those promises from the serial stream and reports any pending promise with the captured history; guest poweroff is cleanup, not the acceptance signal. This isolates firmware, partition, kernel, initramfs, network startup, and rescue endpoint launch before physical USB validation.

The networked boot proof extends that image with `portal-rescue-supervisor`, `portal-rescue-endpoint`, the frozen composition, the board certificate, BusyBox DHCP, and QEMU user networking. The supervisor validates network readiness before launching the endpoint and retries the lifecycle after bounded operator failure. Physical USB writing remains after this proof.

The composition layer sits above both runtime bootstraps. `portal-compose mint` writes one canonical descriptor for the Portal identity, protocol, board profile, authenticated channel, and named execution entry points. Desktop, rescue, and future minimal launchers verify the same detached composition hash and select their local entry point; the descriptor does not carry runtime binaries. The channel is not board meaning: it is the consumer-owned decryption material and continuous-round policy used after anonymous board reads.

The tunnel then negotiates a wake-time basis over HTTP/3 before the first rescue action. The endpoint and operator exchange four timestamps, derive a symmetric offset and uncertainty interval, and validate action windows when actions are opened. Once a long-running write stream is accepted, its distributed stream state is allowed to complete without an artificial transfer deadline; richer authorization policy remains a later contract layer. The minted Portal entropy remains stable while action time validity stays per-wake and per-action. Reboot is a terminal action: after its request stream is finished, the target may close the HTTP/3 pipe as part of shutting down, and the operator accepts that clean `H3_NO_ERROR` only for reboot; the rescue-side scheduled/completed markers remain the proof of the action.

The historical raw-image experiment uses a typed `WriteBootImage` instruction. The operator fetches the pinned Void live image on demand, hashes it before opening the action window, and streams it through the authenticated Portal session. The rescue adapter validates the selected non-removable whole disk, writes and flushes the stream, and reports the verified length and digest. Production physical mutation instead begins with typed `PartitionTarget`, which revalidates the inventoried target identity immediately before writing the Rust-owned GPT layout; Void content is then provisioned into the resulting `VOID` partition. The Rust rescue supervisor bounds the pre-DHCP network wait, pre-operator accept wait, and board publication/request waits so a missing network, operator, or board endpoint cannot hold one phase in an unobservable await indefinitely; timeout transitions report the condition and retry while the USB appliance remains alive.

The next target-image boundary is a Portal-managed GPT disk rather than a raw whole-disk Void ISO. `PORTAL-ESP` owns the disk-local Portal boot path, `PORTAL-RECOVERY` owns durable handoff state, and `VOID` owns the payload partition. The first target reboot is Portal-to-Portal: disk-local recovery reconnects and verifies the durable state before an explicit Void handoff. The QEMU target proof runs with no external rescue drive attached; physical NVMe repartitioning waits for power-cycle, interrupted-state, and Void first-boot proofs.

Before destructive installation, the operator can request a fixed read-only evidence profile. The rescue adapter reports kernel, command line, mounts, memory, dmesg, block devices, network interfaces, PCI/USB bindings, DRM connectors, framebuffer, and `/dev/dri` visibility through typed entries; it does not expose arbitrary remote command execution. WSL is the first evidence proof boundary before musl/QEMU image iteration.

The boot image, network configuration, artifact signing, hardware scope, and persistent diagnostic policy are intentionally left as later design work.

The top staircase exercise is concrete: flash the rescue artifact to a USB drive, boot the machine under repair, start the desktop portal, and observe the board-side handshake negotiate the board-to-tunnel connection.

## Diagnostic boundary

The first library proof establishes the wake and tunnel boundary. Read-only diagnostics, repair preparation, mutation, reboot, authorization, and audit behavior form the next troubleshooting layers.