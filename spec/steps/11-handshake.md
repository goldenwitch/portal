# Step 11: Handshake

The catcher and pitcher run mutual TLS over QUIC with fresh self-signed
certificates for each tunnel. TLS protects the transport, and
[step 12](12-authorize-and-agree-time.md) proves on that connection that both
sides are members of the group.

## Who

The catcher, as TLS client, and the pitcher, as TLS server.

## Settings

| Setting | Used for |
| --- | --- |
| Certificate algorithms and a 16-byte random leaf serial | Leaf issuance |
| TLS 1.3, cipher suites, ALPN `h3` | Tunnel transport |
| `leaf_lifetime_seconds` | Leaf validity |
| `max_peer_leaf_span_seconds` | Peer leaf acceptance |
| `clock_skew_seconds` | Validity checks |
| `handshake_budget_seconds` | Handshake deadline |
| `max_connection_seconds` | Connection deadline |
| `max_concurrent_handshakes`, `max_pending_verifications` | Listener admission |

## Requirements

**Connection**

The catcher connects to the dial address that answered its knock.

**Tunnel credentials**

- For each new tunnel, each portal generates a fresh P-256 keypair and a
  self-signed, role-specific leaf for it. The private key stays local.
- The catcher supplies its leaf through configuration scoped to one connection
  attempt. The pitcher issues a fresh leaf for each new handshake, before the
  handshake consumes it, and keeps each credential associated with its own
  handshake. Two tunnels on one listener get independent keypairs.
- An issuance failure aborts the handshake. A failed attempt retires its key; a
  later attempt issues a new one.

**Certificate profile**

- Every leaf has a positive random serial of at least 128 random bits and at
  most 20 encoded octets, critical `CA=false`, and critical key usage
  `digitalSignature`. Its EKU is exactly `serverAuth` for the pitcher or
  `clientAuth` for the catcher. Unsupported critical extensions fail
  verification.
- TLS CertificateVerify and Finished establish live key possession.

Each side accepts the other's leaf only when its algorithms, usages, and
validity pass the checks below and the peer proves possession of its leaf key
in the live handshake.

**Lifecycle checks**

Let `now` be trusted local Unix seconds and `skew` be `clock_skew_seconds`. A
leaf is issued with `notBefore = now - skew` and
`notAfter = now + leaf_lifetime_seconds`. A peer leaf passes when
`notBefore <= now + skew`, `now - skew < notAfter`, and its validity span is
positive and at most `max_peer_leaf_span_seconds`. Unavailable or untrusted
time fails closed.

At successful authentication, the monotonic connection deadline is the earliest
of `max_connection_seconds` and `notAfter + skew - now` for both leaves. A zero
or negative remainder rejects authentication. The handshake has its own
monotonic budget of `handshake_budget_seconds`.

**TLS configuration**

The pitcher requires a client certificate. Both peers use full handshakes:
resumption storage, session tickets, and 0-RTT are disabled. QUIC connection
migration keeps an existing connection and its credentials; reconnecting
creates a new connection and fresh credentials.

**Listener**

`PortalListener` owns knock verification, per-handshake issuance, catcher
leaf validation, and admission limits. It may serve several active
publications. An incoming handle carries the listener's `MintedPortal`, its
local credential and role, and the validated peer leaf.
`PortalServerSession::accept` consumes that evidence after QUIC establishment;
a caller cannot substitute a raw connection that lacks it.

## Hands on

A TLS connection with a deadline, to
[step 12](12-authorize-and-agree-time.md).
