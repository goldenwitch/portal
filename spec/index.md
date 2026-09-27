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
- [Manifest](manifest.md): the community manifest grammar, its constraints,
  and the community hash.
- [Trust contract](trust.md): security requirements across all steps, proof
  obligations, and the acceptance matrix.

## Settings

The [community manifest](manifest.md)
supplies a value for every Community- and Protocol-scope setting and bounds
for every Local-scope setting. This table is the authoritative inventory of
settings and their scopes.

Community values are identical for every Portal and Dropspot in a community.
Protocol values are identical for interoperating Portals and come from the
manifest like every other value. Each Portal chooses Local values within the manifest's
bounds; they may differ by Portal, but are not per-channel or per-grant settings.
An observable Local value must be explicitly accepted as observable by the
manifest; otherwise, other community members must not be able to observe it.
The Reference value column gives reference values for Community and Protocol
settings and defaults for Local settings; a Local default is not a bound.

`manifest.version` is the community's semantic version and part of its
identity. It is an identifier: every Portal schema and value comes from the
manifest's settings. HTTP/3, TLS 1.3, and X.509 v3 identify external
standards; Cargo versions identify build artifacts. The manifest is fixed when
the community is minted. Changing any hashed value, including only the version,
makes a new community. A Portal may change a Local value within its bounds
without changing the manifest. No message carries a version marker.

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

## Core parameters

The canonical names below identify the core discovery-model quantities;
equations use their symbols. Scope is defined by the [Settings table](#settings).
Community inputs have hard bounds, and the [relations](#relations) constrain
their choices jointly. Derived quantities are computed from their inputs.

| Symbol | Canonical name | Kind | Bounds or derivation | Further definition |
| --- | --- | --- | --- | --- |
| `N` | `dropspot_count` | Community input | Integer, N >= 1; list order defines each index | [Mint the community](steps/01-mint-community.md) |
| `M` | `slots_per_dropspot` | Community input | Integer, M >= 2, large enough to satisfy relation 2 | [Write and store](steps/06-write-and-store.md) |
| `S` | `slot_size_bytes` | Community input | 4 KiB <= S <= 64 KiB | [Seal pitches](steps/05-seal-pitches.md); [write and store](steps/06-write-and-store.md) |
| `q` | `quorum_fraction` | Community input | 0 < q <= 1, with no fixed floor | [Publish](steps/04-publish.md); [seal pitches](steps/05-seal-pitches.md); [observe and hand off](steps/09-observe-and-hand-off.md); [authorize and agree time](steps/12-authorize-and-agree-time.md) |
| `P` | `required_contiguous_rounds` | Community input | Integer, P >= 1 | [Observe and hand off](steps/09-observe-and-hand-off.md); [authorize and agree time](steps/12-authorize-and-agree-time.md) |
| `T` | `round_period` | Community input | 0 < T < G | [Publish](steps/04-publish.md) |
| `G` | `round_gap_limit` | Community input | G > T | [Observe and hand off](steps/09-observe-and-hand-off.md); [knock](steps/10-knock.md) |
| `L` | `mean_poll_interval` | Community input | L > 0 | [Poll](steps/07-poll.md) |
| n/a | `poll_schedule_noise` | Community input | Distribution pending | [Poll](steps/07-poll.md) |
| n/a | `quorum_dropspot_count` | Derived | `ceil(q x N)` | [Seal pitches](steps/05-seal-pitches.md); [observe and hand off](steps/09-observe-and-hand-off.md); [authorize and agree time](steps/12-authorize-and-agree-time.md) |
| `K` | `expected_writes_per_dropspot_per_poll_interval` | Derived | `active_pitcher_count x L / T` | [Relations](#relations) |

### Relations

1. Survival. If at most K other writes land between a pitch and the next read
   of that Dropspot, the pitch is still there with probability at least

```latex
\left(1 - \frac{1}{M}\right)^{K} \approx e^{-K/M}
```

2. Feasibility. The expected number of Dropspots still holding a pitch MUST
   exceed the quorum, or rounds fail without any attacker:

```latex
N \left(1 - \frac{1}{M}\right)^{K} > \lceil qN \rceil
```

3. Capture floors. Presenting a recorded run to a catcher takes at least
   `ceil(q x N)` distinct Dropspot indices; this floor rests on
   [Dropspot binding](steps/05-seal-pitches.md). Blocking every round by
   withholding takes at least `N - ceil(q x N) + 1` distinct indices. These are
   index counts, not fault-domain counts. The two floors always sum to N + 1,
   so raising one lowers the other.
4. Pitcher cost is N x S bytes per round.
5. Catcher cost is N x M x S bytes per poll.
6. Dropspot egress is (number of catchers) x M x S / L bytes per second,
   independent of N.
7. Flood cost. The writes per round needed to keep a catcher out approach the
   following as N grows. At q = 0.25 the measured figure was between 1.35 and
   1.63 x N x M for N from 8 to 64.

```latex
W \approx \left(\ln\frac{1}{q} - \frac{K}{M}\right) N M
```

8. A consequence of 5 and 7: flooding a community costs about ln(1/q) times
   what one catcher spends reading it, whatever N, M and S are. Only q changes
   this ratio. Against the pitcher the ratio is about ln(1/q) x M.
9. A catcher can make a discovery handoff no sooner than (P - 1) x T after the
   first round it observes.

q trades capture against flooding. A higher q raises the capture floor of
relation 3; a lower q raises the flood cost of relations 7 and 8. A community
picks q so that both its required capture floor and its required flood cost are
met, and relation 2 still holds.

Relations 1 to 6 and 9 follow directly from the definitions. Relations 7 and 8
are numerical results from a model whose implementation was compared against
exact rational arithmetic, a direct Markov chain solution, and a literal
slot-by-slot simulation. A search over uneven flood allocations in 400 random
configurations found none better for the flooder than an even split. The model
assumes that every write in a poll interval lands between the pitch and the
read, that Dropspots fail independently, and that a flooder cannot tell which
slot holds a pitch.
