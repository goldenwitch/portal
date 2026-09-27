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

| Setting | Scope | Used for |
| --- | --- | --- |
| G, gap limit | Community | Knock nonce lifetime |
| T, round period | Community | Per-publication live nonce bound |
| `max_active_publications` | Local | Aggregate live nonce bound |

## Requirements

The pitcher stays silent to everyone who cannot prove the preshared trust, and
the catcher trusts a key, never an address.

- Every byte of the knock is indistinguishable from random to anyone without
  the keys.
- The catcher dials only literal IP addresses taken from the handoff's `B`, and
  performs no name lookup.
- The first packet the catcher sends to a pitcher is the knock. The QUIC
  handshake is never the first packet, because a standard handshake names its
  target in a form an on-path observer can read.
- The knock is authenticated under keys derived from the preshared trust,
  bound to the nonce in the `KM` reconstructed from the final round of the
  discovery handoff, and bound to the destination address it is sent to, so a
  captured knock verifies only at that address. The destination enters only
  the knock's keyed authentication.
- The pitcher remembers each knock nonce it has issued until it is older than G
  by the pitcher's own clock, and accepts each nonce at most once.
- With one round every T and retention through age G, at most
  `floor(G / T) + 1` nonces are live per publication. Across all active
  publications, the total is at most
  `max_active_publications x (floor(G / T) + 1)`.
- The pitcher reads every inbound knock silently. It replies only to a knock
  whose authentication, nonce age and first use, and bound destination (the
  address the knock arrived at) all verify, and records any other knock as
  `KnockRejected` locally.
- The pitcher's tunnel listener answers only a source whose knock it accepted.
- The reply proves possession of the round key in that same reconstructed `KM`
  and is bound to a fresh value carried in the knock. The catcher abandons the
  dial unless a valid reply arrives, whatever else the address sends.
- A recorded run replayed after its nonces expire leads to a knock that a live
  pitcher rejects, or that reaches no pitcher.

## Hands on

A valid reply, after which the catcher may start the QUIC handshake to that
address in [step 11](11-handshake.md).

## Pending

- The knock and reply construction, including the encoding of `KM` and its
  threshold shares.
- How destination binding applies when the pitcher is behind address
  translation.
- Pitchers that cannot accept inbound connections; the dial assumes the
  pitcher is dialable.
