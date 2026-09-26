# Portal knock proposal

2026-09-22

## Scope and status

This proposal specifies authenticated direct contact between two portals that already share trust, before their tunnel handshake. It builds on the [Dropspot core specification](Dropspot%20core%20specification.md).

Dropspot discovery supplies a qualifying pitch. This proposal owns the additional pitch material needed for the knock, its retention and acceptance rules, and the gate before tunnel establishment. It does not specify dropspot storage, quorum or polling, or replace the tunnel's own authentication and clock agreement.

The concrete cryptographic construction remains undecided, so this is not yet an implementable wire specification. Open items carry no normative weight.

The words MUST, MUST NOT, SHOULD and MAY are used as in RFC 2119.

## Discovery handoff

The pitcher is the portal that wants to be found; the catcher is the portal that discovers it. A knock is the first packet the catcher sends directly to the pitcher. The dial consists of that knock and the pitcher's reply.

When used with Dropspots, discovery supplies a run of P contiguous observed rounds. Each round's `KM` is split into N index-specific shares, one carried by each pitch; a quorum of `ceil(q x N)` distinct shares reconstructs that round's `KM`. The catcher reconstructs the final round's `KM`, uses its nonce and an address from that pitch's `B` for the knock, then sends one `km_share_block` during session authorization. The pitcher verifies that block before the session becomes ready.

`KM` consists of the round key and knock nonce. Each sealed pitch carries only its own index-specific share, inside the authenticated encryption.

The catcher proves the run with exactly one block of P round records. Each record contains exactly `ceil(q x N)` distinct index-bound pitches and proof that the catcher correctly opened them using its provisioned private decryption key corresponding to the recipient key that sealed them. Shares from different rounds MUST NOT be combined to meet one round's quorum. Pitch signatures alone are insufficient because the pitcher created them and already knows the shares.

The block is the run evidence; it carries the signed pitch contents and their openings rather than a second, separate discovery-run proof. Its exact cryptographic construction and encoding remain open:

| Field | Requirement |
| --- | --- |
| Round key | Part of `KM`; the pitcher proves possession in its reply to a knock. |
| Knock nonce | Part of `KM`; a knock for this round must be bound to this fresh value. |

```mermaid
sequenceDiagram
    participant C as Catcher
    participant P as Pitcher
    Note over C: Qualifying discovery handoff
    C->>P: knock
    Note over P: Verify authentication, nonce, age and destination
    P->>C: reply proving the round key
    Note over C: Verify reply and fresh-value binding
    Note over C,P: Tunnel handshake may begin
```

## The dial

The dial is the first direct contact between the two portals. The pitcher stays silent to everyone who cannot prove the preshared trust, and the catcher trusts a key, never an address.

**The knock**

- The catcher MUST dial only literal IP addresses taken from a pitch. It MUST NOT perform any name lookup as part of dialing.
- The knock MUST be authenticated under keys derived from the preshared trust and MUST be bound to the nonce reconstructed from the final round of the qualifying block.
- The knock MUST be bound to the destination address it is sent to, so that a captured knock is not valid at any other address.

**The pitcher's check**

- The pitcher MUST remember each knock nonce it has issued until that nonce is older than the nonce lifetime by the pitcher's own clock, and MUST accept each nonce at most once.
- The pitcher MUST verify the knock's authentication, that its nonce was issued no longer ago than the nonce lifetime by the pitcher's own clock, that the nonce has not been accepted before, and that the bound destination is the address the knock arrived at.
- If any check fails, the pitcher MUST NOT respond in any way.

**The reply**

- The reply MUST prove possession of the round key and MUST be bound to a fresh value carried in the knock.
- The catcher MUST abandon the dial unless a valid reply arrives. An address that produces no valid reply is treated as wrong, whatever else it sends.

**The tunnel boundary**

The tunnel handshake begins only after a valid reply. It MUST NOT be the first thing sent, because a standard handshake names its target in a form an on-path observer can read.

The knock does not define the subsequent tunnel protocol. Portal's HTTP/3-over-QUIC transport, tunnel authentication, and negotiated clock offset remain separate requirements.

## Nonce lifetime

For the dropspot composition, the nonce lifetime equals the community's gap limit G. Nonce acceptance is not part of dropspot core conformance. Age is checked solely against the pitcher's own clock.

With one round every T and retention through age G, the pitcher retains at most `floor(G / T) + 1` live knock nonces per publication. Across all active publications, the bound is `max_active_publications x (floor(G / T) + 1)`. This bound belongs to the direct-contact lifecycle, not to Dropspot storage.

## Security properties

These claims depend on a construction satisfying the requirements above and are not a cryptographic proof.

**Claimed**

- A pitcher's dial address answers only a knock that proves the preshared trust. To everyone else it is silent.
- A catcher sent to the wrong address, for example by a captured network, reveals its own network address and one opaque packet, and nothing about the pitcher.
- A stale recorded discovery run leads to a knock that a live pitcher rejects as stale or that reaches nobody. The number of colluding Dropspot indices needed to present that run is a discovery property, specified separately.

**Not claimed**

- Hiding the dial. Once the tunnel is up, an observer on the path sees the two addresses connect.
- Establishing a tunnel merely by completing discovery or sending a knock. The reply and the subsequent tunnel handshake must satisfy their own checks.

## Open items

Nothing in this section is normative. Each item is a decision still to be made.

- [ ] Construction of the knock and reply. A one-packet pattern in the style of Noise was suggested and not decided.
- [ ] Threshold-sharing construction for `KM`, cryptographic proof of correct pitch opening, and canonical encodings for shares and `km_share_block`.
- [ ] Formal treatment of the direct-contact attacker claims in a symbolic protocol verifier.