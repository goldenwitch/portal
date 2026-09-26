# Step 11: Handshake

The catcher and pitcher run mutual TLS over QUIC with fresh per-tunnel
certificates, and each checks that the other is exactly the expected portal.

## Who

The catcher, as TLS client, and the pitcher, as TLS server.

## Settings

| Setting | Scope | Used for |
| --- | --- | --- |
| Certificate algorithms and a 16-byte random leaf serial | Protocol | Leaf issuance |
| TLS 1.3, cipher suites, ALPN `h3` | Protocol | Tunnel transport |
| `leaf_lifetime_seconds` | Local | Leaf validity |
| `max_peer_leaf_span_seconds` | Local | Peer leaf acceptance |
| `clock_skew_seconds` | Local | Validity checks |
| `handshake_budget_seconds` | Local | Handshake deadline |
| `max_connection_seconds` | Local | Connection deadline |
| `max_concurrent_handshakes`, `max_pending_verifications` | Local | Listener admission |

## Requirements

**Connection**

The catcher connects to the dial address that answered its knock, uses
`server_name` from `B` to select the expected pitcher policy and as SNI, and
checks it against the pitcher's SAN. The pitcher uses SNI only to select its
local service identity, never as a claimed catcher identity.

**Tunnel credentials**

- For each new tunnel, each portal generates a fresh P-256 keypair and issues a
  role-specific leaf for it, signed by its identity key. The private key stays
  local.
- The catcher supplies its leaf through configuration scoped to one connection
  attempt. The pitcher issues a fresh leaf for each new handshake, before the
  handshake consumes it, and keeps each credential associated with its own
  handshake. Two tunnels on one listener get independent keypairs.
- An issuance failure aborts the handshake. A failed attempt retires its key; a
  later attempt issues a new one.

**Certificate profile**

- The chain is `tunnel leaf -> portal identity -> provisioned root`. The peer
  presents the leaf and its identity certificate, in that order, and the root
  trust store holds only the provisioned root.
- Every leaf has a positive random serial of at least 128 random bits and at
  most 20 encoded octets, critical `CA=false`, and critical key usage
  `digitalSignature`. Its EKU is exactly `serverAuth` for the pitcher or
  `clientAuth` for the catcher. Its sole DNS SAN is the selected `server_name`
  for the pitcher or the provisioned catcher name for the catcher.
- Validation checks both signatures in the chain and the identity certificate's
  portal hash against policy. A leaf's issuer name alone never selects an
  identity, and a valid leaf from another portal under the same root is
  rejected. Unsupported critical extensions fail verification.
- TLS CertificateVerify and Finished establish live key possession.

Each side accepts the other only when the chain, algorithms, usages, and
delegation are valid; the identity and role are authorized for this rendezvous;
the credential passes the lifecycle checks below; and the peer proves
possession of its leaf key in the live handshake.

**Lifecycle checks**

Let `now` be trusted local Unix seconds and `skew` be `clock_skew_seconds`.

```text
notBefore = max(identity.notBefore, root.notBefore, now - skew)
notAfter  = min(identity.notAfter, root.notAfter, now + leaf_lifetime_seconds)
```

Issuance requires `notBefore <= now < notAfter`. For verification, let `lower`
be the latest notBefore and `upper` the earliest notAfter across the leaf,
identity, and root. Require `lower < upper`, `lower <= now + skew`, and
`now - skew <= upper`, then check every certificate at
`validation_time = clamp(now, lower, upper)`, treating `upper` as exclusive.
The peer leaf's validity span must be positive and at most
`max_peer_leaf_span_seconds`. Unavailable or untrusted time fails closed.

At successful authentication, the monotonic connection deadline is the earliest
of `max_connection_seconds` and `upper + skew - now` for both the local and
peer paths. A zero or negative remainder rejects authentication. The handshake
has its own monotonic budget of `handshake_budget_seconds`.

**TLS configuration**

The pitcher requires a client certificate. Both peers use full handshakes:
resumption storage, session tickets, and 0-RTT are disabled. QUIC connection
migration keeps an existing connection and its credentials; reconnecting
creates a new connection and fresh credentials.

**Listener**

`PortalListener` owns knock verification, per-handshake issuance, catcher
certificate validation, and admission limits. It may serve several active
publications. An incoming handle carries the listener profile, local
credential and role, validated peer chain, and SNI association.
`PortalServerSession::accept` consumes that evidence after QUIC establishment;
a caller cannot substitute a raw connection that lacks it.

## Hands on

An authenticated connection with a deadline, to
[step 12](12-authorize-and-agree-time.md).

## Source

Not covered by the proposals, which end at the knock.
