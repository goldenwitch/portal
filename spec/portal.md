# Portal contract

This document specifies the public contract for `portal/src/lib.rs`.
It covers the PortalSession lifecycle, rendezvous state, channel authentication,
and contiguous runs. The [trust contract](trust.md) defines mint-time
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
or secret does not match the selected grant, or a provider
profile that is not the same `Arc` as `profile`.

`PeerDiscovery` is the injected discovery boundary. A provider receives the
session channel, publishes an opaque rendezvous, and discovers an authenticated
peer handoff. The Dropspot community is the only production provider; other
implementations are test doubles. The tunnel is a separate transport. Its `profile(&self) -> Option<&Arc<PortalTrustProfile>>` reports the
retained profile when available; `None` skips the construction-time identity
check for test or explicitly profile-less providers.
`DropspotRendezvousProvider::from_config(&DropspotCommunityConfig, Arc<PortalTrustProfile>)`
retains the supplied profile.
For the provider backed by the Dropspot community, the exact lifecycle
signatures are:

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

A portal may carry the capabilities of both roles. Each session serves one
rendezvous: one channel grant between two portals. Within that rendezvous the
session acts as one role at a time, the one its grant assigns it: as pitcher it
announces and accepts, as catcher it discovers and connects. An operation of
the other role for the same rendezvous fails with `InvalidState` before
touching the network. The same portal may meanwhile act in the other role for a
different rendezvous.

`announce` registers and retains the local publication, then starts emission:
one round every T while the publication is active, with each round's N writes
launched in parallel. It completes at the dispatch boundary of the first round.
Runtime-owned execution keeps dispatched writes alive through completion; write
outcomes remain publication telemetry, while `Announced` records the dispatch
handoff. The returned `PublicationHandle` and the session's retained owner both
support `retire`; the final owner drop also retires the publication and stops
emission. `discover` waits for a qualifying contiguous run and returns the
authenticated handoff for its most recent pitch. `connect` consumes that
handoff, sends the knock, and establishes the direct catcher tunnel only after a
valid reply. `PortalClientSession::connect` likewise takes and consumes an
`AuthenticatedDiscovery`, never a bare `RendezvousContext`. `accept` answers a
valid knock and establishes the direct pitcher tunnel from a configured
listener's incoming handle. The
[API ownership contract](authentication.md#api-ownership) carries the verified
transport/profile evidence across this boundary. `send_request` and
`next_request` forward to the active tunnel role. `close` releases the active
tunnel, sends a normal QUIC close for either role, waits for transport shutdown,
and makes the session closed.

Once connected, `agreement` exposes the negotiated `WakeTimeAgreement` and
`session_nonce` exposes the active tunnel nonce for constructing authenticated
action headers.

The public `PortalSessionState` enum is a compatibility summary. Its variants
remain `Ready`, `Announced`, `Discovered`, `Connected(Catcher | Pitcher)`, and
`Closed`; phase-owned handoffs carry operational authority.

The lifecycle uses three independent handoffs:

```text
local rendezvous --announce--> local PublicationHandle (emits a round every T)
local publication handle + valid knock + accepted QUIC --accept--> active tunnel (pitcher)
qualifying run from the Dropspot community --discover--> AuthenticatedDiscovery
AuthenticatedDiscovery --connect: knock, reply, handshake--> active tunnel (catcher)
active tunnel --request--> request stream
any open phase --close--> Closed
```

Each operation crosses one boundary. Publication owns and emits the local
`PublicationHandle`; discovery owns and emits the `AuthenticatedDiscovery`
peer handoff; connection consumes the peer handoff to establish the catcher
tunnel; acceptance uses the local
handoff to establish the pitcher tunnel; and request operations use the active
tunnel handoff. Handoff ownership remains explicit across every boundary.

The application protocol carried over the tunnel is host-owned. A future
contract layer for restricting discovery to peers that implement a desired
application contract is designed separately.

A pitcher session may announce again before accepting, replacing its
publication handoff. A catcher session may discover again before connecting,
taking the next handoff. The connected phase offers request operations and
`close`; the closed phase offers idempotent `close`.

`DropspotCommunityProfile`, `DropspotIndex`, and `Pitch` are the
community profile, Dropspot index, and pitch types used by the channel
codec. Their storage and HTTP behavior is defined by the Dropspot contract.
`PortalClientSession` and `PortalServerSession`
are defined by the tunnel contract.

## Rendezvous state

`RendezvousContext` is the rendezvous bootstrap for a direct tunnel. It is
valid only when all of these conditions hold:

- `addresses` are one or more literal IP socket addresses satisfying the
  canonical bootstrap profile, never names that need resolving;
- `server_name` is a canonical name selecting locally authorized peer trust;
- `session_nonce` is exactly 32 bytes.

`RendezvousContext::new` generates the nonce. `new_with_nonce` accepts a
caller-provided nonce for deterministic proof. The accessors return the exact
stored values.

The [trust contract](trust.md#tunnel-credentials) defines local issuance and
verification of fresh tunnel credentials. Rendezvous data selects within
provisioned peer policy. Its bootstrap fields are dial addresses, server name,
and session nonce; certificate chains are exchanged in the direct handshake.

The retained local `PublicationHandle` and peer `AuthenticatedDiscovery` are
the corresponding handoffs. `AuthenticatedDiscovery` retains the canonical
bootstrap `B`, round and witnessed-time evidence, knock material, and the
verified peer policy used by connection authorization.

`encode_dropspot_payload` serializes the `PRB3` dial addresses, server name,
and session
nonce representation in the [canonical encoding](authentication.md#canonical-encoding).
`decode_dropspot_payload` accepts only a decodable message that
also satisfies the constructor invariants; malformed or invalid messages return
`ProtocolError::InvalidMessage`.

## Channel derivation and authentication

The channel supplies a provisioned authorization secret and the id/domain
associated with a peer-pair grant. Discovery encryption and sender signatures
follow the [pitch profile](authentication.md#pitch).

`PortalChannel` requires:

- a nonempty channel id and domain, each at most 255 UTF-8 bytes;
- a 32-byte key.

The constructors provide two key boundaries:

- `new` accepts an already-derived 32-byte key;
- `from_grant` wraps the provisioned `ChannelGrant` id, domain, and secret
  without deriving or rediscovering a channel secret.

The former hexadecimal, entropy-derived, and contract-derived channel
constructors are removed by the strict v2 cutover. Channel authorization uses
the provisioned grant; pitch confidentiality uses the catcher's
HPKE public key and sender authorization uses the provisioned Ed25519 policy.

Session proofs use the [exporter-bound authorization](authentication.md#exporter-bound-authorization)
formula and require verified connection context plus the operation stage and
fields. Their HTTP representation is fixed lowercase hexadecimal.

The quorum width q and the contiguous rounds P are community parameters, not
channel or grant properties. A channel carries no round width and no
generation.

## Pitch codec

`ProtocolPayload` is the opaque byte newtype used by discovery and quorum
matching; it does not bind an application protocol.

The discovery codec uses the channel's peer grant and the profile's X25519 and
Ed25519 capabilities to seal and open pitches. The exact sealing context,
signature input, index binding, size bounds, and candidate acceptance order are
owned by the [pitch profile](authentication.md#pitch).

A successful open returns the authenticated round number, witnessed time,
bootstrap bytes, knock material, and peer-policy association. Observation
operates on that verified plaintext. An open or authentication failure
contributes no candidate; local configuration/resource errors remain explicit
failures.

## Contiguous runs

The catcher tracks, per pitcher, the round number and witnessed time of the
last observed round and the length of the current run. Because only higher
rounds are applied, the last observed round is also the highest. An observed
round is applied as follows:

- a round number not higher than the last observed round is ignored and
  changes nothing;
- a round whose number is exactly one more than the last observed round, whose
  witnessed time is later than the last observed witnessed time, and whose
  time difference from it is at most G extends the run by one;
- any other observed round starts a new run of length one.

The run is complete when its length reaches P. Observation of a round, and the
quorum it requires, follow the [Dropspot contract](dropspot.md#catcher).

The executable proof for this contract is in the unit tests under
`portal/src/` and in `portal/tests/public_surface.rs`.
