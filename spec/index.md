# Portal Specifications

These specifications follow one rendezvous from minting to close, one file per
step. Each step states who acts, which settings it uses, what it requires, and
what it hands to the next step.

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

The [community manifest](../proposals/Community%20manifest%20proposal.md)
supplies a value for every Community- and Protocol-scope setting and bounds
for every Local-scope setting. This table is the authoritative inventory of
settings and their scopes.

Community values are identical for every Portal and Dropspot in a community.
Protocol values are identical for interoperating Portals and fixed by the
community's version. Each Portal chooses Local values within the manifest's
bounds; they may differ by Portal, but are not per-channel or per-grant settings.
An observable Local value must be explicitly accepted as observable by the
manifest; otherwise, other community members must not be able to observe it.
The Reference value column gives reference values for Community and Protocol
settings and defaults for Local settings; a Local default is not a bound.

The only Portal community/protocol version is `manifest.version`, a semantic
version that selects every Portal schema. HTTP/3, TLS 1.3, and X.509 v3 identify
external standards; Cargo versions identify build artifacts. Neither is a
Portal community version. The manifest is fixed when the community is minted.
Changing a scope assignment, Community or Protocol value, Local bound, or
supported protocol level requires a new manifest version and community. A
Portal may change a Local value within its bounds without changing the manifest
or community version. No message carries a version marker.

Community parameters are exactly the settings marked Community in this table.

| Setting | Scope | Reference value | Steps |
| --- | --- | --- | --- |
| Community version | Community | Semantic version, fixed at minting | 1 |
| Dropspot list: N and index order | Community | 16 Dropspots | 1, 4, 5, 6, 7, 9, 12 |
| M, slots per Dropspot | Community | 16 | 1, 6, 7 |
| S, slot size | Community | 65536 bytes | 1, 5, 6, 7, 8 |
| q, quorum fraction; quorum is `ceil(q x N)` | Community | Pending | 1, 4, 5, 9, 12 |
| P, contiguous rounds for discovery and readiness proof | Community | Pending | 1, 9, 12 |
| T, round period | Community | Pending | 1, 4, 10 |
| Round coordinate | Protocol | `U64` per publication, starting at 0 | 4, 5, 9, 12 |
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
| `KM` threshold shares, correct-opening proof, and `km_share_block` schema | Protocol | Quorum shares per round; proof of opening; canonical encodings pending | 4, 5, 8, 9, 12 |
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

## Core parameter mapping

The canonical names below identify the core-model quantities; equations retain
their symbols. Scope is defined by the [Settings table](#settings). Core bounds
and formulas are defined in the [Dropspot core parameters](../proposals/Dropspot%20core%20specification.md#parameters).

| Symbol | Canonical name | Kind | Further definition |
| --- | --- | --- | --- |
| `N` | [`dropspot_count`](../proposals/Dropspot%20core%20specification.md#parameters) | Community input | [Mint the community](steps/01-mint-community.md) |
| `M` | [`slots_per_dropspot`](../proposals/Dropspot%20core%20specification.md#parameters) | Community input | [Write and store](steps/06-write-and-store.md) |
| `S` | [`slot_size_bytes`](../proposals/Dropspot%20core%20specification.md#parameters) | Community input | [Seal pitches](steps/05-seal-pitches.md); [write and store](steps/06-write-and-store.md) |
| `q` | [`quorum_fraction`](../proposals/Dropspot%20core%20specification.md#parameters) | Community input | [Publish](steps/04-publish.md); [seal pitches](steps/05-seal-pitches.md); [observe and hand off](steps/09-observe-and-hand-off.md); [authorize and agree time](steps/12-authorize-and-agree-time.md) |
| `P` | [`required_contiguous_rounds`](../proposals/Dropspot%20core%20specification.md#parameters) | Community input | [Observe and hand off](steps/09-observe-and-hand-off.md); [authorize and agree time](steps/12-authorize-and-agree-time.md) |
| `T` | [`round_period`](../proposals/Dropspot%20core%20specification.md#parameters) | Community input | [Publish](steps/04-publish.md) |
| `G` | [`round_gap_limit`](../proposals/Dropspot%20core%20specification.md#parameters) | Community input | [Observe and hand off](steps/09-observe-and-hand-off.md); [knock](steps/10-knock.md) |
| `L` | [`mean_poll_interval`](../proposals/Dropspot%20core%20specification.md#parameters) | Community input | [Poll](steps/07-poll.md) |
| n/a | `poll_schedule_noise` | Community setting | [Poll](steps/07-poll.md) |
| n/a | `quorum_dropspot_count` | Derived: `ceil(quorum_fraction x dropspot_count)` | [Seal pitches](steps/05-seal-pitches.md); [observe and hand off](steps/09-observe-and-hand-off.md); [authorize and agree time](steps/12-authorize-and-agree-time.md) |
| `K` | [`expected_writes_per_dropspot_per_poll_interval`](../proposals/Dropspot%20core%20specification.md#parameters) | Derived: `active_pitcher_count x mean_poll_interval / round_period` | [Dropspot core parameters](../proposals/Dropspot%20core%20specification.md#parameters) |

## Proposals

- [Dropspot core specification](../proposals/Dropspot%20core%20specification.md)
- [Dropspot binding proposal](../proposals/Dropspot%20binding%20proposal.md)
- [Portal knock proposal](../proposals/Portal%20knock%20proposal.md)
- [Community manifest proposal](../proposals/Community%20manifest%20proposal.md)
