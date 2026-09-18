# Portal tunnel contract

This document specifies the QUIC/HTTP/3 session lifecycle implemented by
`portal/src/tunnel.rs`.

## Transport

Portal tunnels use QUIC with HTTP/3 and ALPN `h3`. The client parses the
rendezvous address as a socket address, uses the rendezvous server name for TLS
verification, and connects with the certificate configuration derived from the
rendezvous context.

`PortalClientSession::connect` completes time negotiation before returning a
session. `PortalServerSession::accept` rejects a connection that does not begin
with the same negotiation sequence. `finish` closes the client connection and
waits for the endpoint to become idle.

## Time negotiation

The first request is:

```text
POST /portal.v1.Portal/Time
```

It carries:

- `portal-session-proof`, computed for role `operator`;
- `portal-time-operator-sent-ms`.

The server verifies the proof and returns `200 OK` with:

- `portal-time-endpoint-received-ms`;
- `portal-time-endpoint-sent-ms`;
- `portal-session-proof`, computed for role `endpoint`.

The client verifies the endpoint proof and uses both timestamp pairs to create a
`WakeTimeAgreement`. The second request is:

```text
POST /portal.v1.Portal/Time/Confirm
```

It repeats the operator proof and carries all four exchange timestamps. The
server requires the endpoint timestamps to equal the values it sent, then
returns `200 OK` after establishing the same agreement.

The default clock uncertainty is 250 milliseconds and the default agreement
lifetime is 30 seconds. Negotiation rejects a non-32-byte session nonce, zero
lifetime, reversed timestamp pairs, negative calculated network delay,
uncertainty overflow, and arithmetic overflow.

The agreement stores symmetric operator/endpoint offsets, uncertainty, the
shared establishment time, and the shared expiration time. An action is valid
only when its nonce matches the agreement, its expiration does not exceed the
agreement expiration, and the local clock's uncertainty window is contained by
the action's validity window.

## Authenticated actions

After time confirmation, every server-side request must carry the operator
session proof. The server constructs `ActionValidity` from these headers:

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

## Session streams

After the two time requests, `PortalClientSession::send_request` opens an
HTTP/3 request stream. `PortalServerSession::next_request` accepts the next
request, verifies it, and returns its request, stream, and validated action.
The stream types are the h3 client/server bidirectional request streams.

`finish_server_stream` treats a normal local finish and a remote
`H3_NO_ERROR` termination as successful; other stream errors are returned.

The executable proof for the time, proof, and action invariants is in the
unit tests in `portal/src/lib.rs` and `portal/tests/public_surface.rs`. The
`portal-board-server` end-to-end scenario additionally proves the complete
path from an opaque board rendezvous through a real QUIC/HTTP/3 tunnel and an
authenticated action.
