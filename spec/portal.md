# Portal facade contract

This document specifies the public contract for `portal/src/lib.rs`.
It covers rendezvous state, protocol binding, channel authentication, and
continuous decryption. The [trust contract](trust.md) defines mint-time
provisioning and the security evidence required at runtime handoffs.

## Public types

`Portal` is the root application object. `Portal::new` and `Default` produce
`Phase::Ready`.

`PortalSession` is the convenience lifecycle for a Portal peer conversation.
Its discovery, channel, and provisioned identity/trust configuration supply
the credentials and policy for the handoffs defined below. Credential injection
uses the validated `Arc<PortalTrustProfile>` shared by the session, discovery,
and transport configuration as defined by the
[provisioning profile](authentication.md#provisioned-profile).
`PortalSession::new<D: PeerDiscovery>(discovery: D, channel: PortalChannel,
profile: Arc<PortalTrustProfile>, grant: GrantSelector) ->
Result<PortalSession<D>, PortalSessionError<D::Error>>` resolves the selected
grant. Construction rejects an unknown selector or a channel whose id, domain,
or secret does not match the selected grant.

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
server tunnel from a configured listener's incoming handle. The
[API ownership contract](authentication.md#api-ownership) carries the verified
transport/profile evidence across this boundary. `send_request` and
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

`RendezvousContext` is the rendezvous bootstrap for a direct tunnel. It is
valid only when all of these conditions hold:

- `address` is a socket address satisfying the canonical bootstrap profile;
- `server_name` is a canonical name selecting locally authorized peer trust;
- `session_nonce` is exactly 32 bytes.

`RendezvousContext::new` generates the nonce. `new_with_nonce` accepts a
caller-provided nonce for deterministic proof. The accessors return the exact
stored values.

The [trust contract](trust.md#tunnel-credentials) defines local issuance and
verification of fresh tunnel credentials. Rendezvous data selects within
provisioned peer policy. Its bootstrap fields are address, server name, and
session nonce; certificate chains are exchanged in the direct handshake.

The retained local and peer `RendezvousContext` values are the corresponding
handoffs; each handoff supplies the rendezvous data for its owning operation.

`encode_board_payload` serializes the `PRB2` address, server name, and session
nonce representation in the [canonical encoding](authentication.md#canonical-encoding).
`decode_board_payload` accepts only a decodable message that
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

The channel supplies a provisioned authorization secret and the id/domain
associated with a peer-pair grant. Discovery encryption and sender signatures
follow the [discovery packet profile](authentication.md#discovery-packet).

`PortalChannel` requires:

- a nonempty channel id and domain, each at most 255 UTF-8 bytes;
- a 32-byte key;
- a required decryption width in `1..=16`. The standard board has exactly 16
  endpoint identities and every round needs a distinct one, so wider blocks
  cannot be assigned; `PortalChannel::new` and `ChannelGrant::new` both reject
  `0` and widths above `16`.

The constructors provide two key boundaries:

- `new` accepts an already-derived 32-byte key;
- `from_grant` wraps the provisioned `ChannelGrant` id, domain, secret, and
  quorum width without deriving or rediscovering a channel secret.

The former hexadecimal, entropy-derived, and contract-derived channel
constructors are removed by the strict v2 cutover. Channel authorization uses
the provisioned grant; discovery packet confidentiality uses the recipient's
HPKE public key and sender authorization uses the provisioned Ed25519 policy.

Session proofs use the [exporter-bound authorization](authentication.md#exporter-bound-authorization)
formula and require verified connection context plus the operation stage and
fields. Their HTTP representation is fixed lowercase hexadecimal.

A channel generation is an unsigned 64-bit value. `with_generation` sets it;
`with_random_generation` obtains it from system entropy. `required_rounds` is
the continuity width used by the quorum accumulator.

## Packet codec

The discovery codec uses the channel's peer grant and the profile's X25519 and
Ed25519 capabilities to produce `PDP2` packets. The exact framing, signature
input, HPKE context, size bounds, and candidate acceptance order are owned by
the [discovery packet profile](authentication.md#discovery-packet).

A successful decode returns authenticated generation, round, bootstrap bytes,
and peer-policy association. Quorum matching operates on that verified
plaintext. Decode/authentication failure contributes no candidate; local
configuration/resource errors remain explicit failures.

## Continuous decryption

`ContinuousDecryption` accepts only authenticated generation/round values that
advance contiguously within a generation, or begin a newer generation.
`accepts_generation_round` is the authoritative predicate; the mutator applies
a position only when the predicate accepts it. A disallowed position (a
skipped or backward round within the generation, or an older generation)
leaves the streak and last position unchanged and returns the current
completion state. A newer generation starts a streak of one. A duplicate of
the last position changes nothing. An unauthenticated value resets the streak
and last accepted position. `complete()` becomes true when the streak reaches
`required_rounds`.

The executable proof for this contract is in the unit tests in
`portal/src/lib.rs` and `portal/tests/public_surface.rs`.
