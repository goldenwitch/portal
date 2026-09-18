# Portal facade contract

This document specifies the public contract implemented by `portal/src/lib.rs`.
It covers rendezvous state, protocol binding, channel authentication, and
continuous decryption.

## Public types

`Portal` is the root application object. `Portal::new` and `Default` produce
`Phase::Ready`.

`PortalSession::new(discovery, channel)` creates a `PortalSession`, which is
the convenience lifecycle for a Portal peer conversation. The session owns
the channel used for both board packet authentication and direct tunnel
authorization.

`PeerDiscovery` is the injected discovery boundary. A provider receives the
session channel, announces an opaque rendezvous, and discovers a peer
rendezvous; the board is one provider, and the tunnel is a separate transport.
For the board-backed
provider, `PortalSession::announce` is a fire-and-forget dispatch operation: it
starts all independent board writes in parallel and completes at the dispatch
boundary. Runtime-owned execution keeps dispatched writes alive through
completion; write outcomes remain publication telemetry, while `Announced`
records the dispatch handoff. `discover` waits for a peer rendezvous, `connect`
establishes the direct client tunnel, and `accept` establishes the direct
server tunnel from an accepted QUIC connection. `send_request` and
`next_request` forward to the active tunnel role. `close` releases the active
tunnel and makes the session closed.

Once connected, `agreement` exposes the negotiated `WakeTimeAgreement` and
`session_nonce` exposes the active tunnel nonce for constructing authenticated
action headers.

The public `PortalSessionState` enum is a compatibility summary. Its variants
remain `Ready`, `Announced`, `Discovered`, `Connected(Client | Server)`, and
`Closed`; phase-owned handoffs carry operational authority.

The lifecycle uses three independent handoffs:

```text
local rendezvous --announce--> local publication handoff
local publication handoff + accepted QUIC --accept--> active tunnel (server)
peer rendezvous --discover--> peer handoff
peer handoff --connect--> active tunnel (client)
active tunnel --request--> request stream
any open phase --close--> Closed
```

Each operation crosses one boundary. Announcement owns and emits the local
publication handoff; discovery owns and emits the peer handoff; connection
uses the peer handoff to establish the client tunnel; acceptance uses the local
handoff to establish the server tunnel; and request operations use the active
tunnel handoff. Handoff ownership remains explicit across every boundary.

The local and peer handoffs may coexist. Therefore announcing after discovery
may retain the public `Discovered` summary while adding or replacing the local
publication handoff. The handoffs govern operation preconditions. Announcement
and discovery may be repeated independently before connection. The connected
phase offers request operations and `close`; the closed phase offers
idempotent `close`.

`ProtocolPayload` is owned opaque bytes. `BoardMovement`, `WakeNegotiation`,
`TunnelHandshake`, and `RescueSession` are the consuming states that carry the
Portal conversation. `ProtocolProfile` supplies the typed profile bound by
`ProtocolSession<P>`.

`BoardProfile`, `BoardEndpoint`, and `BoardPacket` are the board identity and
packet types used by the channel codec. Their storage and HTTP behavior is
defined by the board contract. `PortalClientSession` and `PortalServerSession`
are defined by the tunnel contract.

## Rendezvous state

`RendezvousContext` is valid only when all of these conditions hold:

- `address` is non-empty;
- `server_name` is non-empty;
- `certificate_der` is non-empty;
- `session_nonce` is exactly 32 bytes.

`RendezvousContext::new` generates the nonce. `new_with_nonce` accepts a
caller-provided nonce for deterministic proof. The accessors return the exact
stored values.

The retained local and peer `RendezvousContext` values are the corresponding
handoffs; each handoff supplies the rendezvous data for its owning operation.

`encode_board_payload` serializes address, server name, certificate bytes, and
session nonce. `decode_board_payload` accepts only a decodable message that
also satisfies the constructor invariants; malformed or invalid messages return
`ProtocolError::InvalidMessage`.

## State transitions

The public state path is consuming: each transition takes ownership of the
previous state.

```text
BoardMovement
  -> WakeNegotiation
  -> TunnelHandshake -> RescueSession
                    \-> ProtocolSession<P>
```

- `BoardMovement::new` creates the initial state.
- `negotiate` attaches a validated `RendezvousContext`.
- `begin_tunnel` advances to `TunnelHandshake`.
- `establish` produces `RescueSession`.
- `bind` attaches a `ProtocolProfile` directly from `TunnelHandshake` and
  produces `ProtocolSession<P>`.

`ProtocolSession` exposes the bound profile hint and rendezvous context. The
current public type is named `RescueSession`; it is the post-handshake Portal
session type.

## Protocol binding

`ProtocolHint::new` rejects an empty identifier, version, or encoding. A hint is
compatible with another hint only when all three fields are equal.

`ProtocolProfile` supplies one `ProtocolHint`. Binding a profile does not carry
schemas or executable code; it records the profile value in the typed
`ProtocolSession<P>`.

## Channel derivation and authentication

`PortalChannel` requires:

- a non-empty channel id;
- a non-empty domain;
- a 32-byte key;
- at least one required decryption round.

The constructors provide three key boundaries:

- `new` accepts an already-derived 32-byte key;
- `from_key_hex` accepts exactly 64 hexadecimal characters;
- `from_entropy` derives a key from exactly 32 bytes of entropy, the domain,
  and the id using HKDF-SHA256 with salt `portal.channel.v1`;
- `from_contract` adds the literal context `contract` and an exact 32-byte
  contract digest to that derivation.

`session_proof` is HMAC-SHA256 over the literal context
`portal.tunnel.auth.v1`, the session nonce, a zero separator, and the role,
using the channel key. `session_proof_hex` returns its lowercase hexadecimal
form.

A channel generation is an unsigned 64-bit value. `with_generation` sets it;
`with_random_generation` obtains it from system entropy. `required_rounds` is
the continuity width used by the quorum accumulator.

## Packet codec

`PortalChannelCodec::encode` produces a `BoardPacket` with this layout:

```text
nonce:24 bytes (round:u64, generation:u64, endpoint index:u64; little-endian)
 XChaCha20-Poly1305 ciphertext and tag
```

The 24-byte nonce is the little-endian round, generation, and endpoint index.
The associated data is the channel domain, a zero separator, the channel id, a
zero separator, and the endpoint index byte. The plaintext is a
`ProtocolPayload`.

Decode returns no payload when the packet is shorter than 24 bytes or when
XChaCha20-Poly1305 authentication fails. A successful decode returns the
encoded generation, round, and payload.

## Continuous decryption

`ContinuousDecryption` accepts only authenticated generation/round values that
advance contiguously within a generation, or begin a newer generation.
Duplicate rounds do not increase the streak. An unauthenticated value resets
the streak and last accepted position. `complete()` becomes true when the
streak reaches `required_rounds`.

The executable proof for this contract is in the unit tests in
`portal/src/lib.rs` and `portal/tests/public_surface.rs`.
