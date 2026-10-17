# Step 10: Knock

Knocking is the first direct contact between the two portals of a rendezvous,
and the first time either one sends anything to the other. It is where trust
is proved: before it answers anything, the pitcher learns that a catcher took
in one of its windows, and each side learns which public key the other will
hold the tunnel with.

The catcher knocks with each discovery from Step 9: one UDP datagram to each
of the window's addresses, carrying the pin of a fresh tunnel key and keyed
by the window's `key`. The pitcher reads every datagram that reaches those
addresses, silently, and replies only to a knock made with the key of one of
its live windows, with the pin of its own fresh tunnel key. The one idea:
only the pitcher and a catcher that rebuilt the window hold its key, so the
two pins the key vouches for are all the trust the tunnel needs.

## Knock and reply

```math
\begin{aligned}
\mathtt{knock\_key} &= \operatorname{HMAC\text{-}SHA256}(
  \operatorname{Scalar}(\mathtt{key}),
  \operatorname{Text}(\mathtt{"portal.knock.key"})) \\
\mathtt{pin} &= \operatorname{SHA256}(\mathtt{SubjectPublicKeyInfo})
  \text{ of a tunnel key} \\
\mathtt{knock} &= \mathtt{pin}_c \Vert
  \operatorname{HMAC\text{-}SHA256}(\mathtt{knock\_key},
    \operatorname{Text}(\mathtt{"portal.knock"}) \Vert \mathtt{pin}_c) \\
\mathtt{reply} &= \mathtt{pin}_p \Vert
  \operatorname{HMAC\text{-}SHA256}(\mathtt{knock\_key},
    \operatorname{Text}(\mathtt{"portal.knock.reply"}) \Vert
    \mathtt{pin}_c \Vert \mathtt{pin}_p)
\end{aligned}
```

- `key` is a window's `key` from Step 4, which the catcher rebuilds in Step 9.
  It is random and shared only through a quorum of the window's pitches, so
  holding it proves the catcher took in the window, and a pitch sealed under
  `group_key` is the only way to learn any share of it.
- A tunnel key is a fresh key pair of the Protocol block's `tunnel_keys`,
  drawn from secure entropy, and
  `SubjectPublicKeyInfo` is the DER encoding of its public key (RFC 5280).
  $\mathtt{pin}_c$ is the catcher's and $\mathtt{pin}_p$ the pitcher's. A
  private key MUST stay with the portal that drew it and MUST serve only the
  one connection its pin was sent for.
- Every byte of a knock and a reply is indistinguishable from random to
  anyone without `knock_key`: a pin hashes a fresh key, and the rest is an
  HMAC output.
- The knock binds no address: `knock_key` belongs to one window of one
  pitcher, so a knock verifies only at that pitcher, wherever it is sent.

## Knocking

```text
knock(discovery) -> Contact
    knock_key = HMAC-SHA256(Scalar(discovery.key), Text("portal.knock.key"))
    for each address a in discovery.addresses, all launched at once:
        tunnel_key[a] = a fresh tunnel key, pin_c[a] its pin
        send pin_c[a] ‖ HMAC-SHA256(knock_key, Text("portal.knock") ‖ pin_c[a])
            as one UDP datagram from a fresh local socket to a
    on the first datagram from any a that is pin_p ‖ tag, a pin and a tag,
            where tag = HMAC-SHA256(knock_key, Text("portal.knock.reply") ‖ pin_c[a] ‖ pin_p),
            compared in constant time:
        return Contact { discovery, a, the socket, tunnel_key[a], pin_p }
```

- The catcher MUST send a knock only to the literal IP addresses of a
  discovery, and MUST NOT perform a name lookup.
- The knock MUST be the first packet the catcher sends to an address. A QUIC
  handshake is never first, because it names its target in a form an on-path
  observer can read.
- The catcher MUST ignore every datagram that is not a valid reply, whatever
  the address sends, and returns the first address whose reply is valid.
- The catcher SHOULD knock each discovery of a publication as Step 9 hands it
  off, until one knock is answered, and accept a valid reply to any of them.
  The pitcher answers each window once, so a knock or reply that is lost costs
  one window, and a later window of the same publication takes its place.

## Answering

A window is live from the emission of its first round until
`knock_lifetime_ms` after the witnessed time of its last round, by the
pitcher's own clock, while its publication is active.

```text
answer(datagram, source) -> nothing
    check datagram is pin_c ‖ tag, a pin and a tag
    for each live window of each active publication:
        knock_key = HMAC-SHA256(Scalar(window.key), Text("portal.knock.key"))
        if tag = HMAC-SHA256(knock_key, Text("portal.knock") ‖ pin_c),
                compared in constant time:
            check window has answered no knock
            mark window as having answered a knock
            tunnel_key = a fresh tunnel key, pin_p its pin
            admit { source, window, tunnel_key, pin_c }
            send pin_p ‖ HMAC-SHA256(knock_key, Text("portal.knock.reply") ‖ pin_c ‖ pin_p)
                as one UDP datagram from the knocked address to source
            return
    fail KnockRejected
```

- The pitcher MUST read every datagram that reaches its addresses from a
  source it has not admitted with `answer`, and MUST send nothing in response
  to one that fails: a failed `check` or `KnockRejected` is recorded only
  locally.
- The pitcher MUST forget a window's `key` once the window is no longer live.
  A publication then has at most
  `window_rounds + floor(knock_lifetime_ms / round_period_ms)` live windows,
  so `answer` computes at most `max_active_publications` times that many
  HMACs for one datagram, and draws a tunnel key only for a knock that
  verifies.
- Each window MUST answer at most one knock, so a recorded knock replayed
  later gets nothing. A copy of a knock that arrives first admits only a
  source that does not hold the private key behind $\mathtt{pin}_c$, so it
  costs the window and gains nothing.
- A pitcher MUST list only addresses where it receives inbound UDP, and a
  pitcher behind address translation lists its public address. Portal carries
  no relay.

## Consumes

- Each discovery's publication id, window number, `key`, and `addresses`,
  from Step 9.
- The pitcher's active publications and each live window's `key`, from
  Step 4.
- Secure entropy and a clock, from each portal's platform.

## Produces

- For the catcher, a contact: its discovery, the address that replied, the
  socket that knocked, its tunnel key, and $\mathtt{pin}_p$.
- For the pitcher, each admission: the source, the window, its tunnel key,
  and $\mathtt{pin}_c$.
