# Portal tunnel contract

This document specifies the QUIC/HTTP/3 session lifecycle for
the `portal/src/tunnel/` module. The [trust contract](trust.md) governs provisioned trust,
credential issuance, and the evidence required to authenticate each connection.

## Direct contact

The tunnel begins only after the dial defined by the
[Portal knock proposal](../proposals/Portal%20knock%20proposal.md). Its purpose
is that neither the catcher nor the pitcher exposes the other's address.

- The catcher dials only literal IP addresses taken from the discovery handoff
  and performs no name lookup.
- The first packet the catcher sends to a pitcher is the knock. The QUIC
  handshake is never the first packet, because a standard handshake names its
  target in a form an on-path observer can read.
- The knock is authenticated under keys derived from the preshared trust,
  bound to a knock nonce from an observed round, and bound to the destination
  address it is sent to.
- The pitcher remembers each knock nonce it has issued until the nonce is older
  than the nonce lifetime G by the pitcher's own clock, and accepts each nonce
  at most once. At most ceil(G / T) nonces are live.
- The pitcher checks the knock's authentication, the nonce's age and prior use,
  and that the bound destination is the address the knock arrived at. If any
  check fails, the pitcher sends nothing in response.
- The pitcher's tunnel listener answers only a source whose knock it accepted.
- The reply proves possession of the round key and is bound to a fresh value
  carried in the knock. The catcher abandons the dial unless a valid reply
  arrives, whatever else the address sends.
- The QUIC handshake to that address begins only after a valid reply.

Pending: the knock and reply construction, and how destination binding applies
when the pitcher is behind address translation, follow the knock proposal's
open items.

## Transport

Portal tunnels use QUIC with HTTP/3 and ALPN `h3`. The catcher connects to the
dial address that answered its knock, uses the rendezvous server name to
select locally provisioned pitcher identity trust, and verifies the direct
tunnel certificate the pitcher presents.

The pitcher issues its credential before the QUIC/TLS handshake
consumes it. Issuance scope, delegation checks, peer authorization, live key
possession, and connection binding follow the
[tunnel credential contract](trust.md#tunnel-credentials). The catcher has its
local peer trust configuration before connecting. The TLS profile specifies
server-name validation separately from policy selection. Both peers present
fresh role-specific leaves and enforce the
[certificate profile](authentication.md#certificate-profile).

`PortalClientSession::connect` completes time negotiation before returning a
catcher session. `PortalServerSession::accept` rejects a connection that does
not begin with the same negotiation sequence. `finish` closes the role's
connection normally and waits for transport shutdown.

## Time negotiation

The exchange runs over the authenticated transport. The authentication profile
binds Portal authorization to that connection before application operations
are released. The [trust contract](trust.md#environment-and-lifecycle) defines
the initial clock-policy boundary used during certificate verification.

The first request is:

```text
POST /portal.v2.Portal/Time
```

It carries:

- `portal-session-nonce` and `portal-bootstrap-digest`, selecting the active
	local publication and checking its canonical bootstrap;
- `portal-session-proof`, the stage-1 catcher proof;
- `portal-time-catcher-sent-ms`.

The pitcher verifies the proof and returns `200 OK` with:

- `portal-time-pitcher-received-ms`;
- `portal-time-pitcher-sent-ms`;
- `portal-time-lifetime-ms`, the pitcher's remaining connection lifetime offer;
- `portal-session-proof`, the stage-2 pitcher proof.

The catcher verifies the pitcher's proof and uses both timestamp pairs plus the
offer to create a `WakeTimeAgreement`. It takes the minimum of the pitcher's
offer and its own remaining connection deadline, then sends that chosen value in
the second request:

```text
POST /portal.v2.Portal/Time/Confirm
```

It carries the stage-3 catcher proof, all four exchange timestamps, and
`portal-time-lifetime-ms`. The pitcher requires its own timestamps and the
initial catcher timestamp to equal the retained exchange values, requires the
chosen lifetime to be positive and no greater than its stage-2 offer, then
returns `200 OK` with the chosen lifetime and stage-4 pitcher proof after
establishing the same agreement. The catcher verifies that proof and echoed
lifetime before connection is exposed. Exact proof inputs, header syntax,
ordering, and failure behavior follow the
[opening exchange](authentication.md#opening-exchange).

The clock uncertainty is 250 milliseconds. The agreement lifetime is not a
separate fixed policy: it is the chosen remaining connection lifetime, so
`valid_until_shared_millis` tracks the tunnel deadline. Negotiation rejects a
non-32-byte session nonce, a non-positive or over-offer lifetime, reversed
timestamp pairs, negative calculated network delay, uncertainty overflow, and
arithmetic overflow.

The agreement stores symmetric catcher/pitcher offsets, uncertainty, the
shared establishment time, and the shared expiration time. Shared time
promises containment: for either role, the window derived from a local sample
contains the true shared instant. Offsets stay symmetric integers; every
remainder discarded by integer halving (odd offset numerator, odd offset, odd
catcher midpoint, odd network delay) adds one millisecond to the reported
uncertainty, so a zero configured uncertainty still reports the rounding it
absorbed. An action is valid
only when its nonce matches the agreement, its expiration does not exceed the
agreement expiration, and the local clock's uncertainty window is contained by
the action's validity window.

## Authenticated actions

After time confirmation, every request the pitcher receives must carry the
stage-5 catcher action proof. The pitcher constructs `ActionValidity` from these headers:

```text
portal-action-id
portal-action-sequence
portal-action-not-before-ms
portal-action-expires-ms
```

`ActionValidity::new` rejects an empty action id, a non-32-byte nonce, and an
expiration earlier than `not-before`. The pitcher checks the action against the
pitcher clock role and the negotiated agreement before returning a
`PortalServerRequest`.

The tunnel owns connection binding; the application owns execution
multiplicity. The stage-5 proof binds an action to one authenticated
connection, its channel grant, and both identity digests, so a proof cannot be
replayed on another connection. Within a connection the tunnel releases each
verified request once and keeps no seen-id or sequence history: a repeated
action is the authenticated catcher repeating itself. `portal-action-sequence`
is an opaque application-defined value with no monotonicity requirement.
Idempotency, deduplication, and their retained-state lifetime belong to the
consuming application.

Proof verification and action release also enforce the credential and monotonic
deadlines in the [lifecycle policy](authentication.md#lifecycle-policy).

## Session streams

After the two time requests, `PortalClientSession::send_request` opens an
HTTP/3 request stream. `PortalServerSession::next_request` accepts the next
request, verifies it, and returns its request, stream, and validated action.
The stream types are the h3 client/server bidirectional request streams.

`finish_server_stream` treats a normal local finish and a remote
`H3_NO_ERROR` termination as successful; other stream errors are returned.

The executable proof for the time, proof, action, identity, and connection
binding invariants is in the unit tests under `portal/src/`, the public
surface test, and `portal/tests/tunnel_identity.rs`. The
`portal-dropspot-reference` community end-to-end suite additionally proves the
complete path from Dropspot discovery through a real QUIC/HTTP/3 tunnel and an
authenticated action.
