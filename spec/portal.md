# Portal contract

This document specifies the public contract for `portal/src/lib.rs`.
It covers the PortalSession lifecycle, rendezvous state, channel authentication,
and continuous decryption. The [trust contract](trust.md) defines mint-time
provisioning and the security evidence required at runtime handoffs.

## Public types

`PortalSession` is the convenience lifecycle for a Portal peer conversation.
Its discovery, channel, and provisioned identity/trust configuration supply
the credentials and policy for the handoffs defined below. Credential injection
uses the validated `Arc<PortalTrustProfile>` shared by the session, discovery,
and transport configuration as defined by the
[provisioning profile](authentication.md#provisioned-profile).
`PortalSession::new<D: PeerDiscovery>(discovery: D, channel: PortalChannel,
profile: Arc<PortalTrustProfile>, grant: GrantSelector) ->
Result<PortalSession<D>, PortalSessionError<D::Error>>` resolves the selected
grant. Construction rejects an unknown selector, a channel whose id, domain,
secret, or required rounds do not match the selected grant, or a provider
profile that is not the same `Arc` as `profile`.

`PeerDiscovery` is the injected discovery boundary. A provider receives the
session channel, announces an opaque rendezvous, and discovers an authenticated
peer handoff; the Dropspot community is one provider, and the tunnel is a separate
transport. Its `profile(&self) -> Option<&Arc<PortalTrustProfile>>` reports the
retained profile when available; `None` skips the construction-time identity
check for test or explicitly profile-less providers.
`DropspotRendezvousProvider::from_config(&DropspotCommunityConfig, Arc<PortalTrustProfile>)`
retains the supplied profile.
For the provider backed by the Dropspot community,
provider, the exact lifecycle signatures are:

```text
announce(&mut self, RendezvousContext)
  -> Result<PublicationHandle, PortalSessionError<D::Error>>
discover(&mut self)
  -> Result<AuthenticatedDiscovery, PortalSessionError<D::Error>>
connect(&mut self, AuthenticatedDiscovery)
  -> Result<(), PortalSessionError<D::Error>>
PortalClientSession::connect(
  AuthenticatedDiscovery, PortalChannel, Arc<PortalTrustProfile>, ChannelGrant
) -> Result<PortalClientSession, TunnelError>
```

`announce` registers and retains the local publication before fire-and-forget
dispatch: it starts all independent Dropspot writes in parallel and completes at
the dispatch boundary. Runtime-owned execution keeps dispatched writes alive
through completion; write outcomes remain publication telemetry, while
`Announced` records the dispatch handoff. The returned `PublicationHandle` and
the session's retained owner both support `retire`; the final owner drop also
retires the nonce. `discover` waits for a peer and returns the authenticated
handoff. `connect` consumes that handoff and establishes the direct client
tunnel. `PortalClientSession::connect` likewise takes and consumes an
`AuthenticatedDiscovery`, never a bare `RendezvousContext`. `accept` establishes
the direct server tunnel from a configured listener's incoming handle. The
[API ownership contract](authentication.md#api-ownership) carries the verified
transport/profile evidence across this boundary. `send_request` and
`next_request` forward to the active tunnel role. `close` releases the active
tunnel, sends a normal QUIC close for either role, waits for transport shutdown,
and makes the session closed.

Once connected, `agreement` exposes the negotiated `WakeTimeAgreement` and
`session_nonce` exposes the active tunnel nonce for constructing authenticated
action headers.

The public `PortalSessionState` enum is a compatibility summary. Its variants
remain `Ready`, `Announced`, `Discovered`, `Connected(Client | Server)`, and
`Closed`; phase-owned handoffs carry operational authority.

The lifecycle uses three independent handoffs:

```text
local rendezvous --announce--> local PublicationHandle
local publication handle + accepted QUIC --accept--> active tunnel (server)
authenticated peer data from the Dropspot community --discover--> AuthenticatedDiscovery
AuthenticatedDiscovery --connect--> active tunnel (client)
active tunnel --request--> request stream
any open phase --close--> Closed
```

Each operation crosses one boundary. Announcement owns and emits the local
`PublicationHandle`; discovery owns and emits the `AuthenticatedDiscovery`
peer handoff; connection consumes the peer handoff to establish the client
tunnel; acceptance uses the local
handoff to establish the server tunnel; and request operations use the active
tunnel handoff. Handoff ownership remains explicit across every boundary.

The application protocol carried over the tunnel is host-owned. A future
contract layer for restricting discovery to peers that implement a desired
application contract is designed separately.

The local and peer handoffs may coexist. Therefore announcing after discovery
may retain the public `Discovered` summary while adding or replacing the local
publication handoff. The handoffs govern operation preconditions. Announcement
and discovery may be repeated independently before connection. The connected
phase offers request operations and `close`; the closed phase offers
idempotent `close`.

`DropspotCommunityProfile`, `DropspotEndpoint`, and `DropspotPacket` are the
community profile, local endpoint index, and packet types used by the channel
codec. Their storage and HTTP behavior is defined by the Dropspot contract.
`PortalClientSession` and `PortalServerSession`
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

The retained local `PublicationHandle` and peer `AuthenticatedDiscovery` are
the corresponding handoffs. `AuthenticatedDiscovery` retains the canonical
bootstrap `B`, generation/round evidence, and the verified peer policy used by
connection authorization.

`encode_dropspot_payload` serializes the `PRB2` address, server name, and session
nonce representation in the [canonical encoding](authentication.md#canonical-encoding).
`decode_dropspot_payload` accepts only a decodable message that
also satisfies the constructor invariants; malformed or invalid messages return
`ProtocolError::InvalidMessage`.

## Channel derivation and authentication

The channel supplies a provisioned authorization secret and the id/domain
associated with a peer-pair grant. Discovery encryption and sender signatures
follow the [discovery packet profile](authentication.md#discovery-packet).

`PortalChannel` requires:

- a nonempty channel id and domain, each at most 255 UTF-8 bytes;
- a 32-byte key;
- a required decryption width in `1..=4`. The standard Dropspot has 16 slots and
  the hard quorum invariant caps this width at `DROPSPOT_SLOT_COUNT / 4`; every
  round also needs a distinct endpoint identity. `PortalChannel::new` and
  `ChannelGrant::new` both reject `0` and widths above `4`.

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

`ProtocolPayload` is the opaque byte newtype used by discovery and quorum
matching; it does not bind an application protocol.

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
