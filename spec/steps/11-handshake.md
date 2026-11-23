# Step 11: Handshake

The handshake turns an answered knock into a tunnel: HTTP/3 over QUIC, with
TLS 1.3, run as the standards define them. It is the last step of a
rendezvous: trust was proved in the knock, this step only holds each side to
the key the knock vouched for, and the tunnel it produces is generic, for any
protocol built on top of it. A session (Step 12) is one.

The catcher dials the address that answered its knock from Step 10, as the TLS
client, and the pitcher accepts it, as the TLS server, from the source its
knock admitted. Each side authenticates with the tunnel key whose pin it sent
and accepts only the key whose pin it received. The one idea: pinning a key
the window vouched for is all the authentication the tunnel needs, so
nothing here names anyone, reads a clock, or adds to TLS.

## Connection

```text
dial(contact) -> Connection                      # the catcher
    connect over QUIC from contact.socket to contact.address,
        with TLS 1.3, ALPN h3, and no SNI,
        authenticating with contact.tunnel_key
    check the pitcher's key has pin contact.pin_p
    return Connection { contact.discovery's window, pin_c, pin_p }

accept(admission) -> Connection                  # the pitcher
    accept one QUIC handshake from admission.source,
        with TLS 1.3 and ALPN h3,
        authenticating with admission.tunnel_key and requiring a client key
    check the catcher's key has pin admission.pin_c
    return Connection { admission.window, pin_c, pin_p }
```

- Both sides MUST present their tunnel keys as RFC 7250 raw public keys and
  MUST NOT accept a certificate. A key's pin is $\operatorname{Hash}$ of its
  `SubjectPublicKeyInfo`, as in Step 10; a key without the expected pin MUST
  fail the handshake with `PeerNotAuthorized`.
- TLS MUST use the Protocol block's cipher suites and key exchange.
  Resumption, session tickets, and 0-RTT MUST be disabled, so every
  connection proves live possession of both pinned keys in a full handshake.
- The catcher MUST dial from the socket that knocked, so the pitcher sees the
  source it admitted.
- The pitcher MUST NOT send a QUIC packet to a source it has not admitted.
  Each admission admits one handshake; another connection needs another
  knock.
- Each side MUST abandon a handshake that does not complete within
  `handshake_budget_seconds` of the knock's reply, by its own monotonic
  clock, and fail with `DeadlineExceeded`. The budget is a local duration, so
  the two clocks never need to agree.
- The pitcher MUST complete a handshake only if its `Portal` and the window's
  publication are still active, serialized with their retirement, so a
  retired publication never yields a tunnel.
- Each side MUST set QUIC's `max_idle_timeout` to `idle_timeout_seconds`.
  The connection lives as long as it is not idle that long, and QUIC's own
  keep-alive is how a side keeps it: while the application holds the tunnel,
  each side SHOULD send a PING whenever its end has been silent for half of
  `idle_timeout_seconds`, which also keeps any address translation on the
  path open. A conversation in progress is never cut off by age.
- When a handshake fails or is abandoned, or a connection closes or times
  out, each side MUST drop its tunnel key. A closed connection needs a new
  knock.
- A connection stays with the source its knock admitted. The pitcher MUST
  send QUIC's `disable_active_migration` transport parameter (RFC 9000), and
  MUST read a datagram from any other source as Step 10 does, whatever
  connection it names. A portal whose address changes needs a new knock.

## Consumes

- A contact, from Step 10: the catcher's discovery, the address that replied,
  the socket that knocked, its tunnel key, and $\mathtt{pin}_p$.
- Each admission, from Step 10: the source, the window, the pitcher's tunnel
  key, and $\mathtt{pin}_c$.
- A monotonic clock, from each portal's platform.

## Produces

- For each side, a ready tunnel: an HTTP/3 connection authenticated by both
  pinned keys, which the application uses directly or a session joins
  (Step 12), the window it belongs to, and its two pins, $\mathtt{pin}_c$ and
  $\mathtt{pin}_p$.
