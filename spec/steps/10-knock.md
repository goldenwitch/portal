# Step 10: Knock

Knocking is the first direct contact between the two portals of a rendezvous,
and the first time either one sends anything to the other. It turns a
discovery into a reachable pitcher, and it is how the pitcher learns, before
it answers anything, that a catcher took in one of its windows.

The catcher knocks with each discovery from Step 9: one UDP datagram to each
of the window's addresses, keyed by the window's `key`. The pitcher reads
every datagram that reaches those addresses, silently, and replies only to a
knock made with the key of one of its live windows; that knock admits its
source to the handshake. The one idea: only the pitcher and a catcher that
rebuilt the window hold its key, so the key, never an address, is what each
side trusts.

## Knock key

```math
\mathtt{knock\_key} = \operatorname{HMAC\text{-}SHA256}(
  \operatorname{Scalar}(\mathtt{key}),
  \operatorname{Text}(\mathtt{"portal.knock.key"}))
```

```math
\begin{aligned}
\mathtt{fresh} &= 32\,\mathrm{bytes\ of\ secure\ entropy} \\
\mathtt{knock} &= \mathtt{fresh} \Vert
  \operatorname{HMAC\text{-}SHA256}(\mathtt{knock\_key},
    \operatorname{Text}(\mathtt{"portal.knock"}) \Vert \mathtt{fresh}) \\
\mathtt{reply} &= \operatorname{HMAC\text{-}SHA256}(\mathtt{knock\_key},
  \operatorname{Text}(\mathtt{"portal.knock.reply"}) \Vert \mathtt{fresh})
\end{aligned}
```

- `key` is a window's `key` from Step 4, which the catcher rebuilds in Step 9.
  It is random and shared only through a quorum of the window's pitches, so
  holding it proves the catcher took in the window, and a pitch sealed under
  `group_key` is the only way to learn any share of it.
- Every byte of a knock is indistinguishable from random to anyone without
  `knock_key`: `fresh` is uniform, and the rest is an HMAC output.
- The knock binds no address: `knock_key` belongs to one window of one
  pitcher, so a knock verifies only at that pitcher, wherever it is sent.

## Knocking

```text
knock(discovery) -> Contact
    knock_key = HMAC-SHA256(Scalar(discovery.key), Text("portal.knock.key"))
    for each address a in discovery.addresses, all launched at once:
        fresh[a] = 32 bytes of secure entropy
        send fresh[a] ‖ HMAC-SHA256(knock_key, Text("portal.knock") ‖ fresh[a])
            as one UDP datagram to a
    wait at most handshake_budget_seconds for a datagram from any a that equals
        HMAC-SHA256(knock_key, Text("portal.knock.reply") ‖ fresh[a]),
        compared in constant time
    return Contact { discovery, a, fresh[a] }
```

- The catcher MUST send a knock only to the literal IP addresses of a
  discovery, and MUST NOT perform a name lookup.
- The knock MUST be the first packet the catcher sends to an address. A QUIC
  handshake is never first, because it names its target in a form an on-path
  observer can read.
- The catcher MUST ignore every datagram that is not a valid reply, whatever
  the address sends, and returns the first address whose reply is valid.
- The catcher SHOULD knock each discovery of a publication as Step 9 hands it
  off, until one knock is answered. The pitcher answers each window once, so a
  knock or reply that is lost costs one window, and a later window of the same
  publication takes its place.

## Answering

A window is live from the emission of its first round until
`knock_lifetime_ms` after the witnessed time of its last round, by the
pitcher's own clock, while its publication is active.

```text
answer(datagram, source) -> nothing
    check |datagram| = 64
    fresh, tag = datagram split after 32 bytes
    for each live window of each active publication:
        knock_key = HMAC-SHA256(Scalar(window.key), Text("portal.knock.key"))
        if tag = HMAC-SHA256(knock_key, Text("portal.knock") ‖ fresh),
                compared in constant time:
            check window has answered no knock
            mark window as having answered a knock
            admit source to the handshake for handshake_budget_seconds
            send HMAC-SHA256(knock_key, Text("portal.knock.reply") ‖ fresh)
                as one UDP datagram from the knocked address to source
            return
    fail KnockRejected
```

- The pitcher MUST read every datagram that reaches its addresses with
  `answer`, and MUST send nothing in response to one that fails: a failed
  `check` or `KnockRejected` is recorded only locally.
- The pitcher MUST forget a window's `key` once the window is no longer live.
  A publication then has at most
  `window_rounds + floor(knock_lifetime_ms / round_period_ms)` live windows,
  so `answer` computes at most `max_active_publications` times that many
  HMACs for one datagram.
- Each window MUST answer at most one knock, so a recorded knock replayed
  later gets nothing, and a window cannot admit two sources.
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

- For the catcher, a contact: its discovery, the address that replied, and
  the `fresh` of the knock it answered.
- For the pitcher, each admitted source, with the window and `fresh` of the
  knock it answered.
