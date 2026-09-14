# linuximage

This repository develops Portal: a small, symmetric rescue system that lets a live Portal instance find a peer through a moving encrypted board and establish a point-to-point rescue tunnel.

The north-star experience is:

1. Flash a USB with the rescue side.
2. Boot it on the machine under repair.
3. Start the desktop Portal.
4. Let the two live instances find one another through the board, negotiate a tunnel, and begin a rescue session.

## Architecture

Portal is one live object with one business surface. A Portal instance watches the board, recognizes a negotiation addressed to it, establishes a tunnel, communicates through the active protocol, and posts board movement when it wants to wake a peer.

Desktop and musl are runtime bootstraps for the same Portal object:

```mermaid
flowchart LR
	D[Desktop runtime] --> P1[Portal instance]
	M[musl runtime] --> P2[Portal instance]
	P1 <--> B[Moving encrypted board]
	P2 <--> B
	P1 <-->|negotiated tunnel| P2
	P1 --> Q[QUIC]
	P2 --> Q
	Q --> H[HTTP/3]
	H --> G[gRPC and protocol profile]
```

The operator and rescue target are deployment contexts, not different business objects. Their local capabilities and boot environments differ; the Portal conversation remains symmetric.

### Core objects

- **`Portal`**: the flat public application object and live protocol participant.
- **`BoardProfile`**: the ordered set of 16 known board endpoint identities; the USB composition freezes the corresponding server list and trust names.
- **`BoardOrder`**: a validated permutation of the complete board profile used for a serial write or read scan.
- **`BoardEndpoint`**: one identity in the board profile.
- **`BoardEndpointService`**: the canonical per-endpoint service with one current opaque public value. `post` attempts to replace it; `read` returns a snapshot.
- **`BoardPacket`**: opaque material stored at one board endpoint.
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

After the tunnel handshake, the hint binds a consumer-owned typed session. Both Portal instances already contain the message types and protocol implementation; the handshake selects the shared profile rather than transferring definitions.

### Replaceable providers

The objects carry meaning. Providers and adapters carry them through a chosen environment:

- **Board transport** moves packets to and from endpoint services.
- **Packet codec** converts protocol payloads into board packets and back.
- **Reconstructor** combines usable decoded packets across loss.
- **Rendezvous provider** produces a validated `RendezvousContext`.
- **Tunnel adapter** carries the negotiated context through QUIC.
- **HTTP/3 adapter** carries request and response streams over QUIC.
- **Protocol adapter** maps a profile onto application messages.
- **Runtime adapter** supplies desktop or musl sockets, clock, entropy, filesystem, and local capabilities.

The board-backed provider now supplies the same `RendezvousContext` without changing the tunnel service. Loopback remains available as the smallest transport fixture.

## Protocol conversation

The first rescue profile is one conversation carried by successive planes:

```text
Board movement
	-> Wake negotiation
	-> Tunnel handshake
	-> Rescue session
```

The board is the wake plane. It uses an initial 16-endpoint lossy reconstruction profile:

1. Post the same rendezvous payload as an independently authenticated replica to every known endpoint.
2. Read endpoints concurrently and accept the configured replica quorum without waiting for the slowest endpoint.
3. Attempt decryption across every returned packet, without asking the board to interpret any value.
4. Require the frozen continuous-confirmation policy before advancing.

The tunnel is the active plane:

```text
QUIC -> HTTP/3 -> gRPC/application profile
```

The board endpoint service is transport-independent. An in-memory fixture, a hosted QUIC/HTTP/3 service, and future board implementations all honor the same one-value public-surface contract. Multiple encrypted protocols share the board by interpreting values above it.

## Current proof

The repository has two desktop integration levels: a loopback fixture and a host-local routed IPv4 proof. Neither is physical acceptance, but the non-loopback path catches customer-relevant socket-binding and route assumptions that loopback can hide:

- both processes instantiate the shared `portal` library;
- a third process hosts the canonical 16-slot board endpoint service over HTTP/3;
- one Portal publishes a different authenticated rendezvous chunk at every board endpoint;
- the other Portal attempts every endpoint, accepts the configured replica quorum, and gates access on continuous decryption;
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

The board service is the current local network proof. It stores one opaque current value per endpoint and knows nothing about chunks, channels, identities, or protocol meaning. Those behaviors live in the minted composition and the consumer-owned channel codec.

## Repository map

- [Archived Void UEFI USB workflow](experiments/void-uefi-usb/README.md) contains the existing Windows, WSL, GRUB, and Void live-environment experiment.
- [Specification](spec/README.md) owns the design language for the board, protocol, runtime, security, and boot system.
- [Composition contract](spec/package.md) owns the shared Portal descriptor, entry-point selection, and hash verification boundary.
- [Implementation style](spec/style.md) owns the conventions for valid-state construction and generic boundaries.
- [Implementation staircase](spec/roadmap.md) describes the shared progress measure.
- [VINE execution graph](portal.vine) is the Bacchus-validated task graph.
- [`portal`](portal/Cargo.toml) is the core Rust library.
- [`portal-desktop`](portal-desktop/README.md) is the current desktop transport proof.
- [`portal-fixture`](portal-fixture/Cargo.toml) contains deterministic board and loss fixtures.
- [`portal-compose`](portal-package/Cargo.toml) composes and verifies shared Portal descriptors.
- [Cloudflare board Worker](cloudflare/portal-board-worker/README.md) provides the anonymous Durable Object board service.
- [`portal-rescue`](portal-rescue/README.md) is the first musl-target rescue bootstrap.

## Development baseline

Rust formatting, compiler checks, Clippy, and tests are the acceptance gate for each staircase rung:

```powershell
cargo fmt --all -- --check
cargo check --workspace --all-targets
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace --all-targets
```

New work should preserve the flat `Portal` boundary, keep transport and board choices behind providers, and add one focused proof with each new behavior. Tests must protect customer-observable behavior without validating an implementation only against itself; see [Testing and evidence](spec/testing.md).

CI runs four validation boundaries on every push and pull request:

- the full Rust format, check, Clippy, and test gate;
- the Linux IPv4/IPv6 and Windows HTTP/3 support matrix;
- the Cloudflare board Worker type and deployment dry-run;
- the static musl network boot proof under QEMU/OVMF.

The executable technology and network support table lives in [spec/support-matrix.md](spec/support-matrix.md).

CI never deploys Cloudflare resources or writes physical USB media. Cloudflare deployment remains an authenticated manual operation from `cloudflare/portal-board-worker`.

The first rescue-target checks are:

```powershell
rustup target add x86_64-unknown-linux-musl
cargo build -p portal --target x86_64-unknown-linux-musl
cargo check -p portal-rescue --target x86_64-unknown-linux-musl
cargo run -p portal-rescue
```

The library build and target harness check do not require desktop transport dependencies. Producing a runnable musl executable additionally requires an ELF musl linker in the build environment.

The rescue boot tree can be staged without touching a disk:

```powershell
.\portal-rescue\package-rescue.ps1 `
	-KernelPath .\vmlinuz `
	-InitramfsPath .\initramfs `
	-GrubEfiPath .\BOOTX64.EFI `
	-PortalBinaryPath .\target\x86_64-unknown-linux-musl\release\portal-rescue `
	-OutputDirectory .\target\portal-rescue-tree
```

The real QEMU/OVMF boot proof runs in WSL and leaves serial evidence beside the image:

```sh
./portal-rescue/build-qemu-image.sh
./portal-rescue/run-qemu.sh
```

The runner requires `QEMU_BOOT_PROOF=ok` after GRUB, the kernel, initramfs, and `portal-rescue` have completed their handoff.

The USB workflow is kept as a runnable reference. New rescue-tunnel implementation work follows the Portal architecture and the staircase rather than extending the archived scripts.