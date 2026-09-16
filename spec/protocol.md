# Protocol specification

This document defines the conceptual boundary between the wake plane and the tunnel plane. Wire representation grows from this boundary.

## Wake plane

The wake plane is a shared posting board that is:

- encrypted at the content level;
- anonymously accessible to observers and posters;
- watched by nodes that are looking for a relevant wake;
- connected to the point-to-point rescue tunnel through a rendezvous and handshake handoff.

The board is a rendezvous surface carrying encrypted movement, wake information, and the first negotiation state for the tunnel handshake. The tunnel carries the rescue session after that negotiation. Board activity expresses nodes moving through a rendezvous; its mechanism remains an open design layer.

## Initial full-packet quorum profile

The first board profile uses 16 known endpoints as a replicated channel:

1. A writer dispatches the same rendezvous payload as a separately authenticated packet to each listed endpoint through every active source head; dispatch is fire-and-forget.
2. A reader schedules reads concurrently and accepts the configured replica quorum as soon as matching authenticated packets arrive.
3. A slow or missing endpoint is not a round barrier; unfinished reads are cancelled after the logical quorum is satisfied.
4. The confirmation count remains a separate continuous-round policy, so a single replica quorum does not by itself advance the wake.

Each encrypted packet carries a public round number and a random per-process generation in its nonce header. The generation is not board meaning; it separates rescue boots so a reader cannot reuse a prior boot's nonce sequence or combine a stale current value with a new round stream.

The verified composition owns two policy values: `policy.confirmations` is the number of consecutive authenticated logical rounds required before wake acceptance, and `policy.redundancy` names the replication strategy, replica count, and matching-replica quorum for each logical round. The board manifest carries the same policy and composition validation rejects drift between the two copies.

The 16-endpoint count is an initial operational profile chosen to make reachability, loss, redundancy, and handshake negotiation visible together. It is a channel parameter, not a cryptographic claim. Redundancy is a transport scheduling policy; cryptographic construction remains a separate design layer.

The known server list is frozen into the Portal composition carried by the USB and desktop entry points. Each server identity is a board location the client will attempt; the servers do not share or interpret the composition.

## Board endpoint service

Each listed endpoint has one canonical service identity and one current opaque public value. The service owns that surface:

1. `post` attempts to replace the current public value for that endpoint.
2. `read` returns a snapshot of the current public value.
3. The endpoint identity remains attached to every service instance.
4. The board service does not interpret protocol or channel meaning.
5. The board client owns logical endpoint coverage; transport scheduling does not change the logical round.

Cloudflare is one possible anonymous board host: a Worker routes the 16 endpoint identities to independent Durable Objects, each holding one opaque current value. Public TLS authenticates the transport host; Portal channel authentication decides whether returned content counts. The Worker does not receive the channel key.

The service contract is transport-independent. The current desktop proof hosts it through a QUIC/HTTP/3 adapter; focused quorum tests exercise the decision boundary without creating a second runtime provider. Multiple encrypted protocol channels may share the same board surface; channel identity and encryption remain above the board service.

## Continuous decryption

Board movement is a sequence of channel rounds. A consumer channel may require a contiguous run of successfully authenticated and decoded rounds before it yields usable wake or handshake state:

1. A writer dispatches a fresh encrypted full-payload replica across every logical endpoint and active source head.
2. A reader records a replica confirmation only when the packet authenticates and its payload agrees with the candidate round.
3. A missing or slow endpoint does not block a round after the configured replica quorum is reached.
4. A malformed, conflicting, or wrong-key candidate cannot contribute a confirmation.
5. The Portal advances wake negotiation only after the configured continuous-decryption condition is met.

The continuous streak is scoped to one packet generation. Observing a different authenticated generation resets the streak and starts a new logical sequence at that generation's first accepted round.

The board client owns concurrent replica reads, quorum accounting, and cancellation of unfinished reads. The consumer profile owns channel identity, authenticated encryption, confirmation streak policy, and meaning of the redundant payload. The desktop and rescue proof keep those semantics above the anonymous board.

## Quorum invariants

Arrival order is a transport detail, not board meaning. Acceptance may complete as soon as the configured matching-replica quorum arrives:

- every known endpoint is an eligible replica head;
- no unknown endpoint, duplicate, or malformed replica can contribute a confirmation;
- a consistent full-payload replica produces the same result under every valid arrival order;
- a logical round may complete before every endpoint responds once the replica quorum is satisfied;
- loss changes availability, not the result, while the configured replica quorum remains reachable;
- conflicting decoded payloads produce no result regardless of order;
- an empty or entirely malformed set produces no result.

The focused decision-boundary tests cover quorum success, loss, conflicting replicas, malformed packets, and cancellation of unfinished reads. The process proof separately preserves the routed HTTP/3 and tunnel behavior.

## Tunnel plane

The tunnel is established separately after a node reconstructs a valid wake and its handshake negotiation state. Its priority order is:

1. QUIC;
2. HTTP/3 over QUIC;
3. gRPC as the preferred application layer over that stack.

This order is a research and compromise rule. Research establishes the QUIC and HTTP/3 foundation first. A temporary compromise begins at the application layer while the transport priority remains intact.

The current tunnel proof has two authentication layers:

1. The rendezvous carries an ephemeral endpoint certificate through the authenticated Portal channel.
2. The first HTTP/3 request carries an operator proof derived from the minted channel and fresh rendezvous nonce; the endpoint returns a reciprocal endpoint proof before the Ping payload is accepted.

This binds the tunnel to the current wake and proves possession of the minted channel on both sides. QUIC supplies transport encryption and server certificate validation. Exporter-bound session keys and richer authorization remain later work.

## Historical raw-image instruction

`WriteBootImage` is the historical raw-image experiment. The desktop Portal declares the target whole-disk path, byte length, and SHA-256 digest in the authenticated action request, then streams the boot image over the established HTTP/3 session. The rescue Portal validates the target locally before opening it, rejects partitions, removable disks, mounted children, and active holders, writes the stream, flushes the target, and accepts the instruction only when the received length and digest match the declaration.

The production physical workflow uses `PartitionTarget` first. It carries the freshly inventoried target identity, revalidates model, serial, capacity, mounts, and holders immediately before mutation, writes the Rust-owned GPT layout, and reads the GPT structures back. Subsequent Void provisioning targets the resulting `VOID` partition; it does not stream a raw whole-disk ISO.

The initial x86_64 Void payload is the official pinned live image fetched on demand by the operator. It is a raw boot image, not a `void-installer` session. The large payload is not embedded in the rescue artifact or stored in the repository.

Rescue startup treats network acquisition as a sequence of bounded phases. The Rust PID 1 supervisor emits timeout and retry markers when no DHCP lease arrives within its configured finite window, then begins the next acquisition window; persistent DHCP and route supervisors remain active across lease loss and recovery. Board request, replica-round, and pre-operator accept waits are likewise finite and observable.

After mutual tunnel proof, the first HTTP/3 exchange negotiates a `WakeTimeAgreement` from a four-timestamp sample. The agreement carries the fresh wake nonce, symmetric local clock offsets, uncertainty, establishment time, and lifetime. Actions carry their own ID, sequence, time-basis nonce, `not_before`, and `expires_at` values. A Portal accepts an action only when its entire uncertainty window fits inside the action window and the action remains inside the agreement lifetime.

The long-lived Portal identity does not carry time. Time belongs to the wake agreement and to individual actions. The current implementation uses wall-clock milliseconds plus a conservative uncertainty interval; monotonic replay ledgers and richer action authorization remain next layers.

## Interaction protocol

The wake and tunnel carry a versioned interaction protocol. The protocol describes the Portal instances, conversation, negotiation, and transition from wake to rescue session; the board and tunnel provide the channels that carry it.

The first rescue protocol is one profile over a reusable protocol boundary. `portal` hosts that boundary behind its flat public surface, while board, QUIC, HTTP/3, and gRPC adapters carry protocol interactions underneath it. A later profile can describe a different rescue conversation while using the same channel and transport machinery.

The genericity point belongs at the protocol boundary: protocol profiles express interaction meaning, channel adapters move protocol material, and transport adapters provide the underlying path.

## Handshake protocol hint

The generic Portal handshake carries a small protocol hint before the consumer conversation begins. The hint identifies the consumer protocol profile, its version, and the compatible encoding or transport features needed to bind the session.

Both Portal instances already carry the protocol implementation and message types. The hint selects and confirms a shared profile; it does not download schemas, code, or message definitions. After the tunnel binds the profile, the consumer-owned protocol carries its typed messages and state transitions.

The Portal core owns hint exchange and profile binding. A consumer protocol owns its message vocabulary, codec, capabilities, and handlers. A Portal tunnel therefore remains arbitrary while a bound `ProtocolSession<P>` gives the consumer a typed conversation.

## First protocol conversation

The initial rescue profile is one conversation carried across successive channels:

1. **Board movement:** two Portal instances create and observe a moving protocol payload.
2. **Wake negotiation:** reconstruction yields the shared context for the tunnel handshake.
3. **Tunnel handshake:** the two Portal instances continue that context into a direct QUIC path.
4. **Rescue session:** HTTP/3 and the application layer carry the active interaction.

Each phase produces typed context for the next phase. The profile therefore follows one conversation while the board, wake, QUIC, HTTP/3, and application layers provide different carriers.

## Wake-to-tunnel boundary

The eventual handoff has only this shape for now:

1. One Portal instance causes a board change carrying wake and handshake negotiation state.
2. The other Portal instance reconstructs the relevant encrypted wake while preserving anonymous observation.
3. The wake negotiation gives both Portal instances a shared handshake context and enough rendezvous information for the tunnel attempt.
4. QUIC continues that negotiated context into the point-to-point tunnel.
5. HTTP/3 and the application protocol continue over the established tunnel.

Wake fields, polling, cadence, handshake fields, protocol profile contents, cryptographic construction, and gRPC service methods are later layers on this handoff.

## Open questions

- How should a future transport preserve full-packet replica quorum without introducing a second runtime path?
- What does a board post contain, and how does a node recognize relevance?
- What does "anonymous access" mean for reading, posting, and proving authority?
- What is the smallest handshake negotiation state the board needs to carry?
- Does the board carry a rendezvous address, a one-time capability, or a movement signal that the tunnel resolves?
- How do the board-side handshake turns produce the shared context consumed by QUIC?
- How are the 16 known endpoints hosted, versioned, and updated alongside rescue artifacts?
- What is the minimal protocol-hint identity and version shape?
- Which compatibility facts belong in the generic hint, and which belong in the consumer protocol?
- Which dimensions of the interaction protocol are generic: message vocabulary, state transitions, capabilities, encoding, or transport binding?
- How is the board kept from becoming the tunnel?
- How is the tunnel bound to the wake while keeping wake recognition and tunnel authorization distinct?
- What QUIC, HTTP/3, and gRPC implementation combination satisfies the priority order?