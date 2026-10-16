# Step 11: Handshake

The handshake turns an answered knock into an encrypted connection: HTTP/3
over QUIC, with mutual TLS 1.3. It gives the tunnel its transport and its
deadline, and nothing more; Step 12 proves on this connection that both ends
hold the window's key.

The catcher dials the address that answered its knock from Step 10, as the TLS
client, and the pitcher accepts it, as the TLS server, only from a source its
knock admitted. Each side issues a fresh self-signed leaf for this one
connection and checks the other's. The one idea: a leaf names no one and
proves nothing about the group; it only proves that the same key holds the
connection from end to end.

## Leaf

Let `now` be trusted local Unix seconds and `skew` be `clock_skew_seconds`.

```text
issue(role) -> Leaf
    key = a fresh P-256 keypair from secure entropy
    return a self-signed X.509 v3 certificate for key, signed with ECDSA-SHA256:
        serial: 16 bytes of secure entropy as an unsigned integer, drawn again if 0
        notBefore: now - skew
        notAfter: now + leaf_lifetime_seconds
        basicConstraints, critical: CA=false
        keyUsage, critical: digitalSignature
        extKeyUsage: serverAuth for the pitcher, clientAuth for the catcher

check_leaf(leaf, role) -> nothing
    check leaf is X.509 v3 with a P-256 key and an ECDSA-SHA256 signature
    check its serial is positive and at most 20 encoded octets
    check basicConstraints is critical with CA=false
    check keyUsage is critical and exactly digitalSignature
    check extKeyUsage is exactly serverAuth for the pitcher, clientAuth for the catcher
    check it has no critical extension other than these
    check notBefore <= now + skew and now - skew < notAfter
    check 0 < notAfter - notBefore <= max_peer_leaf_span_seconds
```

- A failed `check` in `check_leaf` MUST fail with `CredentialInvalid`, and an
  unavailable or untrusted clock MUST fail with `ClockUnavailable`.
- Each connection attempt MUST issue its own leaf, and its private key MUST
  stay local. A failed attempt MUST drop its key, and a later attempt issues a
  new one, so two tunnels, even on one listener, never share a key.
- A leaf names no one: it is self-signed, and its holder is trusted only once
  Step 12 succeeds on its connection.

## Connection

```text
dial(contact) -> Connection                      # the catcher
    leaf = issue(catcher)
    connect over QUIC to contact.address with TLS 1.3, ALPN h3, and no SNI,
        presenting leaf
    check_leaf(the pitcher's leaf, pitcher)
    return Connection { contact, leaf, peer: the pitcher's leaf, deadline }

accept(source) -> Connection                     # the pitcher
    check source is admitted by Step 10 and starts no other handshake
    leaf = issue(pitcher)
    accept the QUIC handshake from source with TLS 1.3, ALPN h3,
        presenting leaf and requiring a client leaf
    check_leaf(the catcher's leaf, catcher)
    return Connection { the admitting knock's window and fresh, leaf,
                        peer: the catcher's leaf, deadline }
```

- `dial` MUST run only after Step 10's reply, to the address that sent it, so
  the knock is always the first packet.
- The pitcher MUST hand each datagram from a source it has not admitted to
  Step 10's `answer`, and MUST NOT send a QUIC packet to that source. An
  admission lasts `handshake_budget_seconds` from the reply and admits one
  handshake; another needs another knock.
- TLS MUST use the Protocol block's cipher suites and key exchange, and each
  side MUST prove live possession of its leaf's key with CertificateVerify and
  Finished. Resumption, session tickets, and 0-RTT MUST be disabled, so every
  connection runs a full handshake with fresh leaves.
- The handshake MUST finish within `handshake_budget_seconds` of its start, by
  each side's monotonic clock, or fail with `DeadlineExceeded`.
- The pitcher MUST hold at most `max_concurrent_handshakes` handshakes in
  progress and at most `max_pending_verifications` connections that finished
  the handshake but are not yet ready, and MUST fail any more with
  `CapacityExceeded`.
- QUIC connection migration keeps a connection and its leaves; a new
  connection needs a new knock and new leaves.

## Deadline

```text
deadline = now + min(max_connection_seconds,
                     notAfter + skew - now of each side's leaf)
```

- Each side MUST fix the deadline when its handshake succeeds, as a monotonic
  instant, and MUST fail the handshake when it is not in the future.
- Each side MUST close the connection at its deadline.

## Consumes

- A contact, from Step 10: the catcher's discovery, the address that replied,
  and the knock's `fresh`.
- Each admitted source, with its window and `fresh`, from Step 10.
- Secure entropy and a clock, from each portal's platform.

## Produces

- For each side, a connection: its window, the knock's `fresh`, its own leaf
  and private key, the peer's leaf, and its deadline.
