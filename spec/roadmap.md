# Implementation staircase

The north star is a flashable USB rescue side: boot it on the machine under repair, start the desktop side of `portal`, reconstruct the wake through the moving encrypted board, establish over QUIC and HTTP/3, and reach a controlled rescue workflow.

The staircase gives us a shared progress measure. Each rung adds one observable capability and carries its own artifact and repeatable proof.

## Tracking a rung

Every rung has four parts:

- **Capability:** the new behavior we can name together;
- **Artifact:** the smallest thing we can inspect or run;
- **Proof:** the observation that demonstrates the capability;
- **Advance:** the condition that lets us climb to the next rung.

The working states are `current`, `next`, `queued`, and `proven`. A rung changes one primary boundary at a time.

## R0: Shared shape

State: `proven`

Capability: the wake board, tunnel, `portal` library, and transport priority have a shared vocabulary.

Artifact: the documents in this `spec/` directory.

Proof: the user and implementation work refer to the same staircase.

Advance: choose the first library boundary to make executable.

## R1: Portal library

State: `reviewing`

Capability: one Rust library exposes the flat public surface used by both Portal instances and hosts a generic interaction-protocol boundary.

Artifact: a compiling `portal` crate, an initial phased protocol profile, and a small root-level consumer fixture.

Proof: two Portal consumers compile against the same public surface while the phased protocol profile remains behind it.

Advance: the library can host the first board and tunnel adapters.

## R2: Board movement

State: `reviewing`

Capability: two Portal instances move a message through an initial 16-endpoint lossy reconstruction profile.

Artifact: a canonical board endpoint service, HTTP/3 board service, validated reader-order boundary, known endpoint profile, phased protocol-payload path, and movement fixture behind `portal`.

Proof: the writer posts one packet to every listed endpoint and the reader visits all 16 one at a time across the writer/reader ordering matrix, attempts decryption across the set, and reconstructs a library-level wake plus tunnel-handshake negotiation state from the usable subset. Valid write/read pairs preserve consistent results; loss, empty, malformed, and conflicting payloads have explicit outcomes.

Advance: define the wake-negotiation phase and its transition into the shared protocol context.

## R3: Wake rendezvous

State: `reviewing`

Capability: two Portal instances share a typed rendezvous context reconstructed from the board for a tunnel attempt.

Artifact: the board-backed rendezvous provider and the portal-owned protocol phase boundary.

Proof: separate Portal processes read the board announcement and reach the tunnel handshake; loopback and host-local routed paths are reported as different evidence levels.

Advance: continue the shared protocol context into a direct transport handshake.

## R4: QUIC path

State: `reviewing`

Capability: two desktop Portal instances continue the negotiated wake handshake into a point-to-point QUIC path.

Artifact: a QUIC adapter behind the library surface that carries the negotiated protocol context.

Proof: a repeatable desktop-to-desktop QUIC session consumes the negotiated handshake context and reaches an agreed transport state.

Advance: carry the next protocol layer over that path.

## R5: HTTP/3 path

State: `reviewing`

Capability: the desktop tunnel carries HTTP/3 over the established QUIC path.

Artifact: an HTTP/3 adapter behind `portal`.

Proof: a repeatable HTTP/3 exchange crosses the same desktop tunnel.

Advance: select and attach the application layer.

## R6: gRPC application

State: `reviewing`

Capability: the initial interaction-protocol profile carries its first gRPC application exchange over HTTP/3.

Artifact: the smallest library-owned protocol profile and application contract that proves the gRPC layer.

Proof: two Portal instances complete one authenticated application exchange through the flat `portal` surface.

Advance: compose board movement and transport into one desktop flow.

## R7: Desktop rescue flow

State: `reviewing`

Capability: board movement leads through one generic protocol profile to a complete Portal-to-Portal desktop session.

Artifact: a three-process local board proof with two Portal consumers, the HTTP/3 board service, a board-backed rendezvous provider, and the phased protocol/tunnel layers.

Proof: an automated run starts the board service, publishes a rendezvous across the 16 slots, reconstructs it serially, and completes the Portal-to-Portal Ping exchange.

Advance: move the same library boundary onto the rescue target.

## R8: musl target

State: `queued`

Capability: the rescue library and its known board endpoint profile run in the first musl target environment.

Artifact: a musl build, known endpoint profile, and minimal target harness.

Proof: the target harness reaches the same board-to-tunnel lifecycle as the desktop endpoint.

Advance: package the target through the boot path.

## R9: GRUB endpoint

State: `reviewing`

Capability: a reproducible GPT/UEFI rescue image lets GRUB start the musl rescue environment and its `portal` adapter.

Artifact: the GPT/EFI image builder, GRUB serial menu, selected kernel, BusyBox initramfs, musl library, and SHA-256 evidence.

Proof: QEMU/OVMF boots the real image, serial output fulfills the initramfs and boot promises, the initramfs launches `portal-rescue`, and the runner reports `QEMU_BOOT_PROOF=ok` with any pending promise on failure.

Advance: validate the image on target hardware, then attach the operator's actual rescue workflow.

## R10: Portal composition

State: `reviewing`

Capability: a user composes one Portal definition that desktop, rescue, and minimal execution entry points can select consistently.

Artifact: the `portal-compose` tool, canonical `portal-composition-v1` descriptor, detached composition hash, and named execution entry points.

Proof: one descriptor verifies, both desktop and rescue launchers consume its frozen channel, the musl rescue endpoint reaches the desktop operator through encrypted chunks and continuous rounds, and verification rejects a tampered composition hash without requiring runtime binaries to be copied into the composition.

Advance: have the desktop and rescue launchers consume the same composition during execution, then validate the composition on physical USB hardware.

## R11: Operator rescue workflow

State: `queued`

Capability: an operator can flash the rescue side, boot the target, start the desktop side, and move from wake to an authorized, observable troubleshooting session.

Artifact: the first end-to-end consumer experience over the stable library surface.

Proof: a human can repeat the USB-to-desktop workflow and see the target identity, negotiated handshake, tunnel state, and chosen rescue operation.

Advance: add further diagnostic and repair layers one rung at a time.

## Later layers

The staircase can grow with detailed wake fields, cryptographic construction, richer gRPC services, reachability infrastructure, repair capabilities, and additional architectures. Each becomes its own rung with a visible artifact and proof.