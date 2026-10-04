# Step 10: Knock

The catcher makes first direct contact with a knock. A knock that reaches the
wrong location reveals only the catcher's own network address and one opaque
packet. The pitcher silently reads every knock and responds only to a valid
one.

```mermaid
sequenceDiagram
    participant C as Catcher
    participant P as Pitcher
    Note over C: Discovery handoff
    C->>P: knock
    Note over P: Verify authentication, nonce, age and destination
    P->>C: reply proving the round key
    Note over C: Verify reply and fresh-value binding
    Note over C,P: Tunnel handshake may begin
```

## Who

A catcher, as knocker, and the pitcher.

## Settings

| Setting | Used for |
| --- | --- |
| `round_gap_limit_ms` | Knock nonce lifetime |
| `round_period_ms` | Per-publication live nonce bound |
| `max_active_publications` | Aggregate live nonce bound |
| `knock_round_key`, `knock_nonce`, `knock`, `knock_reply` labels | Knock and reply |

## Requirements

The pitcher stays silent to everyone who cannot prove the preshared trust, and
the catcher trusts a key, never an address. From the final round's
`knock_material`:

```math
\begin{aligned}
\mathtt{round\_key} &= \operatorname{HMAC\text{-}SHA256}(\mathtt{knock\_material},
  \operatorname{Text}(\mathtt{"portal.knock.round_key"})) \\
\mathtt{knock\_nonce} &= \operatorname{HMAC\text{-}SHA256}(\mathtt{knock\_material},
  \operatorname{Text}(\mathtt{"portal.knock.nonce"})) \\
\mathtt{fresh} &= 32\,\mathrm{bytes\ of\ secure\ entropy} \\
\mathtt{knock} &= \mathtt{fresh} \Vert
  \operatorname{HMAC\text{-}SHA256}(\mathtt{round\_key},
    \operatorname{Text}(\mathtt{"portal.knock"}) \Vert
    \mathtt{knock\_nonce} \Vert \mathtt{fresh} \Vert \mathtt{destination}) \\
\mathtt{reply} &= \operatorname{HMAC\text{-}SHA256}(\mathtt{round\_key},
  \operatorname{Text}(\mathtt{"portal.knock.reply"}) \Vert
  \mathtt{knock\_nonce} \Vert \mathtt{fresh})
\end{aligned}
```

`knock_material` enters as its 32-byte scalar encoding, and `destination` is
the dialed address in the bootstrap's `address` encoding
([encoding](../encoding.md#bootstrap)). The knock is one UDP datagram to
`destination`, and the reply is one UDP datagram back to the knock's source.

- Every byte of the knock is indistinguishable from random to anyone without
  the keys: `fresh` is uniform, and the rest is an HMAC output.
- The catcher dials only literal IP addresses taken from the handoff's
  `bootstrap`, and performs no name lookup.
- The first packet the catcher sends to a pitcher is the knock. The QUIC
  handshake is never the first packet, because a standard handshake names its
  target in a form an on-path observer can read.
- A captured knock verifies only for a publication whose bootstrap lists its
  destination. A pitcher behind address translation lists its public address,
  so the binding holds there.
- A pitcher MUST list only addresses where it receives inbound UDP; Portal
  carries no relay.
- The pitcher remembers each round's `knock_material` until its knock nonce is
  older than `round_gap_limit_ms` by the pitcher's own clock, and accepts each
  nonce at most once.
- With one round every `round_period_ms` and retention through age
  `round_gap_limit_ms`, at most
  `floor(round_gap_limit_ms / round_period_ms) + 1` nonces are live per
  publication. Across all active publications, the total is at most
  `max_active_publications x (floor(round_gap_limit_ms / round_period_ms) + 1)`.
- The pitcher reads every inbound knock silently. It checks the knock's HMAC
  against each live nonce and each address its publications list, compares in
  constant time, replies only to a knock that verifies with a nonce not yet
  used, and records any other knock as `KnockRejected` locally.
- The pitcher's tunnel listener answers only a source whose knock it accepted.
- The reply proves possession of the round key and is bound to `fresh`. The
  catcher abandons the dial unless a valid reply arrives, whatever else the
  address sends.
- A recorded run replayed after its nonces expire leads to a knock that a live
  pitcher rejects, or that reaches no pitcher.

## Hands on

A valid reply, after which the catcher may start the QUIC handshake to that
address in [step 11](11-handshake.md).
