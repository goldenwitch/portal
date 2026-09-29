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

## Requirements

The pitcher stays silent to everyone who cannot prove the preshared trust, and
the catcher trusts a key, never an address.

- Every byte of the knock is indistinguishable from random to anyone without
  the keys.
- The catcher dials only literal IP addresses taken from the handoff's
  `bootstrap`, and
  performs no name lookup.
- The first packet the catcher sends to a pitcher is the knock. The QUIC
  handshake is never the first packet, because a standard handshake names its
  target in a form an on-path observer can read.
- The knock is authenticated under keys derived from the preshared trust,
  bound to the nonce in the `knock_material` reconstructed from the final
  round of the
  discovery handoff, and bound to the destination address it is sent to, so a
  captured knock verifies only at that address. The destination enters only
  the knock's keyed authentication.
- The pitcher remembers each knock nonce it has issued until it is older than
  `round_gap_limit_ms` by the pitcher's own clock, and accepts each nonce at
  most once.
- With one round every `round_period_ms` and retention through age
  `round_gap_limit_ms`, at most
  `floor(round_gap_limit_ms / round_period_ms) + 1` nonces are live per
  publication. Across all active publications, the total is at most
  `max_active_publications x (floor(round_gap_limit_ms / round_period_ms) + 1)`.
- The pitcher reads every inbound knock silently. It replies only to a knock
  whose authentication, nonce age and first use, and bound destination (the
  address the knock arrived at) all verify, and records any other knock as
  `KnockRejected` locally.
- The pitcher's tunnel listener answers only a source whose knock it accepted.
- The reply proves possession of the round key in that same reconstructed
  `knock_material`
  and is bound to a fresh value carried in the knock. The catcher abandons the
  dial unless a valid reply arrives, whatever else the address sends.
- A recorded run replayed after its nonces expire leads to a knock that a live
  pitcher rejects, or that reaches no pitcher.

## Hands on

A valid reply, after which the catcher may start the QUIC handshake to that
address in [step 11](11-handshake.md).

## Pending

- The knock and reply construction.
- How destination binding applies when the pitcher is behind address
  translation.
- Pitchers that cannot accept inbound connections; the dial assumes the
  pitcher is dialable.
