# Portal tunnel contract

This document specifies the QUIC/HTTP/3 session lifecycle for
the `portal/src/tunnel/` module. The [trust contract](trust.md) governs provisioned trust,
credential issuance, and the evidence required to authenticate each connection.

## Transport

Portal tunnels use QUIC with HTTP/3 and ALPN `h3`. The client parses the
rendezvous address as a socket address, uses the rendezvous server name to
select locally provisioned peer identity trust, and connects with the direct
tunnel certificate presented by the accepting portal.

The accepting portal issues the credential before the QUIC/TLS handshake
consumes it. Issuance scope, delegation checks, peer authorization, live key
possession, and connection binding follow the
[tunnel credential contract](trust.md#tunnel-credentials). The client has its
local peer trust configuration before connecting. The TLS profile specifies
server-name validation separately from policy selection. Both peers present
fresh role-specific leaves and enforce the
[certificate profile](authentication.md#certificate-profile).

`PortalClientSession::connect` completes time negotiation before returning a
session. `PortalServerSession::accept` rejects a connection that does not begin
with the same negotiation sequence. `finish` closes the role's connection
normally and waits for transport shutdown.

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
- `portal-session-proof`, the stage-1 operator proof;
- `portal-time-operator-sent-ms`.

The server verifies the proof and returns `200 OK` with:

- `portal-time-endpoint-received-ms`;
- `portal-time-endpoint-sent-ms`;
- `portal-time-lifetime-ms`, the endpoint's remaining connection lifetime offer;
- `portal-session-proof`, the stage-2 endpoint proof.

The client verifies the endpoint proof and uses both timestamp pairs plus the
offer to create a `WakeTimeAgreement`. It takes the minimum of the endpoint
offer and its own remaining connection deadline, then sends that chosen value in
the second request:

```text
POST /portal.v2.Portal/Time/Confirm
```

It carries the stage-3 operator proof, all four exchange timestamps, and
`portal-time-lifetime-ms`. The server requires its endpoint timestamps and the
initial operator timestamp to equal the retained exchange values, requires the
chosen lifetime to be positive and no greater than its stage-2 offer, then
returns `200 OK` with the chosen lifetime and stage-4 endpoint proof after
establishing the same agreement. The client verifies that proof and echoed
lifetime before connection is exposed. Exact proof inputs, header syntax,
ordering, and failure behavior follow the
[opening exchange](authentication.md#opening-exchange).

The clock uncertainty is 250 milliseconds. The agreement lifetime is not a
separate fixed policy: it is the chosen remaining connection lifetime, so
`valid_until_shared_millis` tracks the tunnel deadline. Negotiation rejects a
non-32-byte session nonce, a non-positive or over-offer lifetime, reversed
timestamp pairs, negative calculated network delay, uncertainty overflow, and
arithmetic overflow.

The agreement stores symmetric operator/endpoint offsets, uncertainty, the
shared establishment time, and the shared expiration time. Shared time
promises containment: for either role, the window derived from a local sample
contains the true shared instant. Offsets stay symmetric integers; every
remainder discarded by integer halving (odd offset numerator, odd offset, odd
operator midpoint, odd network delay) adds one millisecond to the reported
uncertainty, so a zero configured uncertainty still reports the rounding it
absorbed. An action is valid
only when its nonce matches the agreement, its expiration does not exceed the
agreement expiration, and the local clock's uncertainty window is contained by
the action's validity window.

## Authenticated actions

After time confirmation, every server-side request must carry the stage-5
operator action proof. The server constructs `ActionValidity` from these headers:

```text
portal-action-id
portal-action-sequence
portal-action-not-before-ms
portal-action-expires-ms
```

`ActionValidity::new` rejects an empty action id, a non-32-byte nonce, and an
expiration earlier than `not-before`. The server checks the action against the
endpoint clock role and the negotiated agreement before returning a
`PortalServerRequest`.

The tunnel owns connection binding; the application owns execution
multiplicity. The stage-5 proof binds an action to one authenticated
connection, its channel grant, and both identity digests, so a proof cannot be
replayed on another connection. Within a connection the tunnel releases each
verified request once and keeps no seen-id or sequence history: a repeated
action is the authenticated operator repeating itself. `portal-action-sequence`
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
binding invariants is in the unit tests in `portal/src/lib.rs`, the public
surface test, and `portal/tests/tunnel_identity.rs`. The
`portal-dropspot-server` end-to-end scenario additionally proves the complete
path from an opaque Dropspot rendezvous through a real QUIC/HTTP/3 tunnel and a
authenticated action.
