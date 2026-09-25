# Portal Specifications

These specifications follow one rendezvous from minting to close, one file per
step. Each step states who acts, which settings it uses, what it requires, and
what it hands to the next step. The [proposals](#proposals) are the desired
path; where the specifications differ from them, the difference is listed
under [Alignment with the proposals](#alignment-with-the-proposals).

## Process

```mermaid
flowchart TD
    S1[1 Mint a community] --> S2[2 Mint a portal] --> S3[3 Open a session]
    S3 -->|pitcher| S4[4 Publish] --> S5[5 Seal pitches] --> S6[6 Write and store]
    S3 -->|catcher| S7[7 Poll]
    S6 --> S7 --> S8[8 Open slots] --> S9[9 Observe and hand off]
    S9 --> S10[10 Knock] --> S11[11 Handshake] --> S12[12 Authorize and agree time]
    S12 --> S13[13 Carry actions] --> S14[14 Retire and close]
```

| Step | Who | Hands on |
| --- | --- | --- |
| 1 [Mint a community](steps/01-mint-community.md) | Community minter | Community parameters and the Dropspot list |
| 2 [Mint a portal](steps/02-mint-portal.md) | Portal minter | `Arc<PortalTrustProfile>` |
| 3 [Open a session](steps/03-open-session.md) | Portal | A session with one role for one rendezvous |
| 4 [Publish](steps/04-publish.md) | Pitcher | An active publication emitting a round every T |
| 5 [Seal pitches](steps/05-seal-pitches.md) | Pitcher | N pitches per round, each bound to its index |
| 6 [Write and store](steps/06-write-and-store.md) | Pitcher, Dropspot | Each pitch in a random slot |
| 7 [Poll](steps/07-poll.md) | Catcher | Every slot of every Dropspot, per poll |
| 8 [Open slots](steps/08-open-slots.md) | Catcher | Verified pitches |
| 9 [Observe and hand off](steps/09-observe-and-hand-off.md) | Catcher | `AuthenticatedDiscovery` for the most recent pitch |
| 10 [Knock](steps/10-knock.md) | Catcher, pitcher | A valid reply |
| 11 [Handshake](steps/11-handshake.md) | Catcher, pitcher | An authenticated connection |
| 12 [Authorize and agree time](steps/12-authorize-and-agree-time.md) | Catcher, pitcher | A ready tunnel and `WakeTimeAgreement` |
| 13 [Carry actions](steps/13-carry-actions.md) | Catcher, pitcher | Released requests |
| 14 [Retire and close](steps/14-retire-and-close.md) | Catcher, pitcher | Retired publications and closed tunnels |

## Reference

- [Vocabulary](vocabulary.md): the canonical terms every step uses.
- [Encoding](encoding.md): byte rules and the bootstrap schema.
- [Trust contract](trust.md): security requirements across all steps, proof
  obligations, and the acceptance matrix.

## Settings

Every fixed value comes from the community's manifest, as proposed in the
[Community manifest proposal](../proposals/Community%20manifest%20proposal.md).
Values shown are the reference community's. Scopes follow that proposal:
Community values are identical for every member of a community, Protocol values
are fixed by the community's version, and Local values are each portal's own
choice within its bounds. A community's version uses semantic versioning and is
fixed when the community is minted; no message carries a version marker.

| Setting | Scope | Reference value | Steps |
| --- | --- | --- | --- |
| Community version | Community | Semantic version, fixed at minting | 1 |
| Dropspot list: N and index order | Community | 16 Dropspots | 1, 5, 6, 7, 9 |
| M, slots per Dropspot | Community | 16 | 1, 6, 7 |
| S, slot size | Community | 65536 bytes | 1, 5, 6, 7, 8 |
| q, quorum width | Community | Pending | 1, 9 |
| P, contiguous rounds | Community | Pending | 1, 9 |
| T, round period | Community | Pending | 1, 4, 10 |
| Round coordinate | Protocol | `U64` per publication, starting at 0 | 4, 5, 9 |
| G, gap limit and knock nonce lifetime | Community | Pending | 1, 9, 10 |
| L, mean poll interval | Community | Pending | 1, 7 |
| Poll noise | Community | Pending | 1, 7 |
| Dial-address limit | Community | Pending | 1, 4 |
| Dropspot request deadline | Community | 5 s | 6, 7 |
| Well-known port and target names | Community | 80; `dropspot-00` onward | 1 |
| SNI for IP-literal Dropspots | Community | `dropspot.invalid` | 6, 7 |
| Dropspot paths | Community | `/dropspot/{index}/write`, `/read` | 6, 7 |
| Discovery and tunnel labels | Protocol | `portal.discovery.*`, `portal.tunnel.*`, `EXPORTER-Portal-Authorization` | 5, 8, 12 |
| Pitch cryptography | Protocol | HPKE `0x0020`/`0x0001`/`0x0003`, Ed25519 | 2, 5, 8 |
| Index encoding | Protocol | `U16` | 5, 8 |
| Bootstrap schema and nonce width | Protocol | Address list, name, 32-byte nonce | 4, 5, 8, 12 |
| Canonical name limits | Protocol | 253-byte name, 63-byte label | 2, 4 |
| Channel id and domain limit, channel secret | Protocol | 255 bytes, 32 bytes | 2, 3 |
| Certificates | Protocol | X.509 v3, P-256, ECDSA-SHA256, 16-byte serial | 2, 11 |
| TLS | Protocol | TLS 1.3, AES-128-GCM or ChaCha20-Poly1305, ALPN `h3` | 6, 7, 11 |
| Opening paths and headers | Protocol | `/portal.Portal/Time`, `/Time/Confirm`, `portal-*` | 12 |
| Clock uncertainty | Protocol | 250 ms | 12 |
| Negotiation close | Protocol | `0x100`, `tunnel negotiation failed` | 12 |
| Action id limit | Protocol | 255 bytes | 13 |
| `leaf_lifetime_seconds` | Local | 3600 | 11 |
| `max_peer_leaf_span_seconds` | Local | 86400 | 11 |
| `publication_lifetime_seconds` | Local | 3600 | 4, 14 |
| `handshake_budget_seconds` | Local | 30 | 11, 12 |
| `max_connection_seconds` | Local | 3600 | 11, 12 |
| `clock_skew_seconds` | Local | 30 | 11 |
| `max_concurrent_handshakes` | Local | 64 | 11 |
| `max_active_publications` | Local | 64 | 4 |
| `max_pending_verifications` | Local | 256 | 11 |

## Alignment with the proposals

Every normative statement of the proposals appears in the step it governs. The
specifications refine or go beyond the proposals in these places:

| # | Proposal | Specifications | Status |
| --- | --- | --- | --- |
| 1 | Witnessed time is the pitcher's clock "at the moment of writing". | One witnessed time per round, shared by its N pitches, so pitches of a round agree ([step 4](steps/04-publish.md)). | To discuss. |
| 2 | The proposals end at the knock. | Steps 11 to 14 specify the tunnel, time agreement, actions, and close. | Beyond the proposals' scope, and intended. |

## Pending decisions

- The uniform encoding `U` ([step 5](steps/05-seal-pitches.md)).
- The poll-noise distribution ([step 7](steps/07-poll.md)).
- Single-poll or accumulated observation, and what P is for ([step 9](steps/09-observe-and-hand-off.md)).
- The knock construction, the encoding of `K`, and destination binding behind
  address translation ([step 10](steps/10-knock.md)).
- Manifest publication, the reference community's pending values, and the
  capture floor and flood cost that set q ([step 1](steps/01-mint-community.md)).

## Proposals

- [Dropspot core specification](../proposals/Dropspot%20core%20specification.md)
- [Dropspot binding proposal](../proposals/Dropspot%20binding%20proposal.md)
- [Portal knock proposal](../proposals/Portal%20knock%20proposal.md)
- [Community manifest proposal](../proposals/Community%20manifest%20proposal.md)
- [Engineering opens](../engineering-opens.vine) tracks the engineering
  questions raised while adopting them.

## Remediation

- [Remediation plan](../remediation.vine) records audit evidence, decisions,
  ownership, and acceptance criteria.
- [Dropspot community remediation](../dropspot-community-remediation.vine)
  records the follow-on process and community work.
