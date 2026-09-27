# Dropspot core specification

2026-09-21 · @Someone

## Scope and status

This document specifies the core level of the dropspot rendezvous: two portals that already share trust find each other through untrusted shared stores, without announcing who they are. Its scope ends at the discovery handoff; direct contact and tunnel establishment are separate concerns.

The companion [Portal knock proposal](Portal%20knock%20proposal.md) specifies authenticated direct contact before a tunnel handshake. The [Dropspot binding proposal](Dropspot%20binding%20proposal.md) specifies how a pitch is tied to the dropspot it is written to.

The words MUST, MUST NOT, SHOULD and MAY are used as in RFC 2119.

```mermaid
sequenceDiagram
    participant P as Pitcher
    participant D as Dropspots (N)
    participant C as Catcher
    loop every round
        P->>D: write one pitch to each
    end
    loop every poll
        C->>D: read all slots
    end
    Note over C: P contiguous rounds observed
    Note over C: Most recent round available for handoff
```

The pitcher only ever writes to dropspots and the catcher only ever reads from them. Any subsequent direct exchange is outside this specification.

## Terms

| Term | Meaning |
| --- | --- |
| Dropspot | A shared store holding a fixed number of equal-sized slots. |
| Slot | One fixed-size cell of a dropspot. It always holds bytes that look like noise. |
| Community | A set of N dropspots that share one set of parameters. |
| Portal | One end of the tunnel being set up. A portal acts as a pitcher or a catcher for a given peering. |
| Pitcher | The portal that wants to be found. It writes to dropspots and never reads them. |
| Catcher | The portal that looks for a pitcher. It reads dropspots and never writes to them. |
| Pitch | One sealed message from a pitcher, exactly one slot in size. |
| Publication | One sequence of rounds from a pitcher, with one bootstrap and one identifier. Each publication is an independent axis; a pitcher may run several in parallel. |
| Round | One numbered emission within a publication: one pitch for that round written to each dropspot in the community, each bound to the dropspot it is written to. |
| Poll | One read of every slot of every dropspot in the community by a catcher. |
| Observed round | A round whose pitch the catcher has opened from at least a quorum of dropspots. |
| Contiguous run | A sequence of observed rounds of one publication that satisfies the contiguity rule. |
| Discovery handoff | The most recent pitch in a qualifying contiguous run, made available for a subsequent direct connection attempt. |
| Preshared trust | The key material the two portals hold in advance: X.509 identities under a shared root, an X25519 key each pitch is sealed to, an Ed25519 key each pitch is signed with, and a channel secret. The Portal specifications define it in full. |

## The dropspot

A dropspot holds M slots of S bytes each and supports exactly two operations. It needs no accounts, no sessions and no knowledge of what any slot contains.

**State**

- A dropspot MUST hold exactly M slots, each exactly S bytes.
- Every slot MUST be initialized with random bytes, so that a never-written slot cannot be told apart from a written one.

**Read**

- A read MUST return all M slots. There is no operation that reads a subset.
- A read MUST NOT require the caller to identify itself.

**Write**

- A write carries exactly S bytes and replaces the contents of one slot.
- The slot MUST be chosen uniformly at random from all M slots. Every slot is equally likely, including one written a moment ago.
- Neither the writer nor anyone else may choose or influence the slot. The operation takes no slot argument.
- A write MUST NOT require the caller to identify itself.
- A write returns no information about which slot was replaced.

This specification requires uniform choice and does not say how a dropspot achieves it. A writer cannot verify the choice at core level. That limit is recorded under Security properties.

Overwrites are expected. A pitch that is replaced before any catcher reads it is simply lost, and the pitcher's next round serves as the retry.

## Core parameters

Community parameters are all settings marked Community in the [Portal Settings
table](../spec/index.md#settings). This specification defines the core subset
used by its discovery model: the ordered list of N Dropspots, slots per
Dropspot M, slot size S, quorum fraction q, contiguous rounds P, round period
T, gap limit G, mean poll interval L, and poll-schedule noise.

Different communities may choose different valid settings. A community's
manifest is fixed when it is minted; changing a scope assignment, a Community
or Protocol value, a Local bound, or a supported protocol level requires a new
version and community. No message reserves room for additions or carries a
version marker. How a community publishes and authenticates its manifest
remains open. The [Community manifest proposal](Community%20manifest%20proposal.md)
defines the manifest model.

## The pitch

A pitch is exactly S bytes that only a holder of the preshared trust can open, and that look like random bytes to everyone else.

**Outer form**

- A pitch MUST be sealed with authenticated encryption under keys derived from the preshared trust.
- A pitch MUST be exactly S bytes. Padding MUST be applied inside the encryption.
- A pitch MUST NOT contain any cleartext header, version marker, length or identifier.
- Every byte of a pitch MUST be indistinguishable from uniform random bytes to anyone without the keys. Any public-key material carried outside the encryption MUST use an encoding with this property.

**Payload**

Inside the encryption, a pitch carries at least:

| Field | Requirement |
| --- | --- |
| Publication | The 32-byte publication nonce carried in the bootstrap `B`. |
| Round number | The round's coordinate on its publication's axis: an unsigned 64-bit value, 0 for the first round and one more for each round after it. |
| Witnessed time | One value from the pitcher's own clock for the round, shared by all N pitches. No agreement with any other clock is assumed. |
| Dial addresses | One or more literal IP socket addresses in `B`; names that need resolving are not permitted. |
| Knock material share | The pitch's index-specific `KM_share_i`, carried in `R`. A quorum of `ceil(q x N)` distinct indexes reconstructs `KM`; fewer shares reveal no information about it. |

`KM` contains the round key and knock nonce. Its threshold sharing and use in a contiguous run are defined by the Portal specifications.

The Portal representation in [step 5](../spec/steps/05-seal-pitches.md) puts
the publication nonce, dial addresses, and server name in `B`, then carries
`round`, witnessed time, `B`, and `KM_share_i` in the signed inner record `R`.
The community hash and Dropspot index are cryptographic-context inputs, not
pitch payload fields.

A catcher finds pitches by trying to open every slot it reads. A slot that fails to open is ignored, and failure carries no meaning.

**Dropspot binding**

Each pitch MUST be bound to the one dropspot it is written to, as specified in the [Dropspot binding proposal](Dropspot%20binding%20proposal.md). The pitcher seals with that dropspot's index and the catcher opens with the index it read from, so a pitch copied to another dropspot fails to open there. Without binding, anyone who reads one dropspot could bring a round to quorum on the others.

## Pitcher behaviour

A pitcher emits one round per round period for as long as it wants to be found, and never reads anything back.

- In each round the pitcher MUST write one pitch to every dropspot in the community, each bound to the dropspot it is written to.
- Writes are fire and forget. The pitcher MUST NOT retransmit a round. If a round is lost, the next round takes its place.
- The pitcher MUST NOT read from any dropspot. No input from a dropspot ever reaches the pitcher, so a hostile dropspot has no channel into it.
- Within a publication, the first round's number MUST be 0 and each later round's number MUST be one more than the previous. Witnessed times MUST strictly increase with them. A publication MUST end before 2^64 rounds.
- Publications are independent axes. A pitcher MAY run several publications in parallel, and a pitcher that restarts begins a new publication.

A dropspot sees the network address a pitcher writes from, and can associate that address with the bytes written. This is accepted at core level.

## Catcher behaviour

A catcher reads everything on a schedule that depends on nothing it sees, and makes a discovery handoff available only after P contiguous observed rounds.

**Polling**

- Each poll MUST read every slot of every dropspot in the community.
- The catcher MUST NOT write to any dropspot.
- Poll timing MUST follow the community's schedule, with the community's noise applied, so that every catcher looks the same to a dropspot.
- Poll timing MUST NOT depend on the content of any slot, on any pitcher's timing, or on whether the catcher has found what it wants. Polling continues unchanged after a discovery handoff and any subsequent direct connection attempt.

**Observed rounds**

- The quorum is ceil(q x N) dropspots.
- A round is observed when the catcher has correctly opened and verified at least `ceil(q x N)` index-specific `KM` shares from distinct Dropspots, and those shares reconstruct that round's `KM`.

**Runs**

The catcher does not care what a round's number is, only whether the rounds it collects are contiguous.

- Round numbers are compared only within one publication. Each publication is an independent axis.
- Per publication, the catcher keeps a set of runs. An observed round extends the run it follows under the contiguity rule; otherwise it starts a new run of length one. It never breaks or discards another run.
- Old pitches linger on honest dropspots by chance. They can only form or extend old runs, never disturb a current one.
- The catcher drops a run once its last witnessed time is more than the gap limit behind the newest witnessed time it has observed from that pitcher. Both times come from the pitcher's clock.

**Contiguity**

An observed round extends a run only if all of these hold:

1. It belongs to the run's publication, and its round number is exactly one more than the run's last round.
2. Its witnessed time is later than the run's last witnessed time.
3. The difference between those two witnessed times is no more than the gap limit.

Both times in the comparison come from the pitcher's clock, so the catcher's own clock plays no part and no clocks need to agree.

**Discovery handoff**

When a run reaches P rounds, the catcher MAY make the most recent pitch in the run available for a direct connection attempt, including its dial addresses and any additional sealed connection material. For the Portal session, the discovery handoff also carries the P-round quorum-share block required by [step 12](../spec/steps/12-authorize-and-agree-time.md); the pitcher verifies correct opening of every pitch in the block before the session becomes ready. If several runs reach P together, the one whose most recent pitch has the latest witnessed time goes first. This handoff does not establish that the pitcher is currently reachable or authorize a tunnel. Direct authentication belongs to the separate connection protocol.

## Parameters

Community inputs have hard bounds, and the relations below constrain their
choices jointly. Derived quantities are computed from the inputs and are not
configured separately.

| Symbol | Canonical name | Meaning | Bounds or derivation |
| --- | --- | --- | --- |
| `N` | [`dropspot_count`](../spec/index.md#core-parameter-mapping) | Dropspots in the community | Integer, N >= 1; list order defines each index |
| `M` | [`slots_per_dropspot`](../spec/index.md#core-parameter-mapping) | Slots per Dropspot | Integer, M >= 2, and large enough to satisfy relation 2 |
| `S` | [`slot_size_bytes`](../spec/index.md#core-parameter-mapping) | Slot size, equal to pitch size | 4 KiB <= S <= 64 KiB; identical across the community |
| `q` | [`quorum_fraction`](../spec/index.md#core-parameter-mapping) | Fraction used to choose the per-round quorum | 0 < q <= 1, with no fixed floor; `quorum_dropspot_count = ceil(q x N)` |
| `P` | [`required_contiguous_rounds`](../spec/index.md#core-parameter-mapping) | Contiguous observed rounds required for discovery and the readiness proof | Integer, P >= 1 |
| `T` | [`round_period`](../spec/index.md#core-parameter-mapping) | Round period | 0 < T < G |
| `G` | [`round_gap_limit`](../spec/index.md#core-parameter-mapping) | Maximum witnessed-time gap between consecutive rounds | G > T; the five-minute value used in analysis is an example, not a selected setting |
| `L` | [`mean_poll_interval`](../spec/index.md#core-parameter-mapping) | Mean interval between a catcher's polls | L > 0; identical for every catcher in the community |
| `n/a` | [`poll_schedule_noise`](../spec/index.md#core-parameter-mapping) | Community-wide variation applied to poll timing | Distribution is pending; see [step 7](../spec/steps/07-poll.md) |
| `n/a` | [`quorum_dropspot_count`](../spec/index.md#core-parameter-mapping) | Distinct Dropspot indices required for one observed round | Derived: `ceil(q x N)` |
| `K` | [`expected_writes_per_dropspot_per_poll_interval`](../spec/index.md#core-parameter-mapping) | Expected writes landing on one Dropspot during one mean poll interval | Derived: `active_pitcher_count x L / T` |

**Relations**

1. Survival. If at most K other writes land between a pitch and the next read of that dropspot, the pitch is still there with probability at least

```latex
\left(1 - \frac{1}{M}\right)^{K} \approx e^{-K/M}
```

2. Feasibility. The expected number of dropspots still holding a pitch MUST exceed the quorum, or rounds fail without any attacker:

```latex
N \left(1 - \frac{1}{M}\right)^{K} > \lceil qN \rceil
```

3. Capture floors. Presenting a recorded run to a catcher takes at least ceil(q x N) distinct Dropspot indices. This floor rests on Dropspot binding; without it, one reader of one Dropspot suffices. Blocking every round by withholding takes at least N - ceil(q x N) + 1 distinct indices. These are index counts, not fault-domain counts: one fault domain may control multiple indices. The two floors always sum to N + 1, so raising one lowers the other.
4. Pitcher cost is N x S bytes per round.
5. Catcher cost is N x M x S bytes per poll.
6. Dropspot egress is (number of catchers) x M x S / L bytes per second, independent of N.
7. Flood cost. The writes per round needed to keep a catcher out approach the following as N grows. At q = 0.25 the measured figure was between 1.35 and 1.63 x N x M for N from 8 to 64.

```latex
W \approx \left(\ln\frac{1}{q} - \frac{K}{M}\right) N M
```

8. A consequence of 5 and 7: flooding a community costs about ln(1/q) times what one catcher spends reading it, whatever N, M and S are. Only q changes this ratio. Against the pitcher the ratio is about ln(1/q) x M.
9. A catcher can make a discovery handoff no sooner than (P - 1) x T after the first round it observes.

**Choosing q**

q trades capture against flooding. A higher q raises the capture floor of relation 3. A lower q raises the flood cost of relations 7 and 8. A community picks q so that both its required capture floor and its required flood cost are met, and relation 2 still holds. No fixed value of q is assumed.

**How these were checked**

Relations 1 to 6 and 9 follow directly from the definitions. Relations 7 and 8 are numerical results from a model whose implementation was compared against exact rational arithmetic, a direct Markov chain solution and a literal slot-by-slot simulation. A search over uneven flood allocations in 400 random configurations found none better for the flooder than an even split.

The model assumes that every write in a poll interval lands between the pitch and the read, that dropspots fail independently, and that a flooder cannot tell which slot holds a pitch.

## Security properties

Secrecy and authentication at core level rest on the preshared trust alone and never on any dropspot behaving well. Availability and metadata do depend on dropspots, within the limits below.

**Claimed**

- A dropspot cannot read a pitch, forge one, or alter one without detection. It can only drop, delay, withhold or re-present pitches.
- A dropspot cannot tell which slots hold pitches, whose they are, or which slot any reader cares about.
- A catcher writes nothing, so no dropspot holds anything that ties a catcher to a pitcher.
- A pitcher accepts no input from dropspots, so a hostile dropspot cannot attack it through the protocol.
- A pitch copied from one dropspot into another fails to open at the second, so it cannot help a round reach quorum.
- A recorded run re-presented later needs at least ceil(q x N) colluding Dropspot indices. Rejection of a stale direct connection attempt belongs to the connection protocol, not to discovery alone.

**Not claimed at core level**

- Protection against flooding. Relation 8 sets the cost, and at small slot sizes that cost is within reach of a single ordinary connection. A Dropspot's host MAY limit writes per network address as an operational measure.
- That a dropspot chooses slots uniformly. A dropspot could skew the choice, hold a slot indefinitely, or show different readers different contents, and nothing at this level detects it.
- Hiding that a pitcher or catcher uses a community. Dropspots see the network addresses of writers and readers and the times they appear.
- Authentication, freshness, or metadata protection of a subsequent direct exchange. These are outside dropspot core; the [Portal knock proposal](Portal%20knock%20proposal.md) addresses that boundary.
- Protection of past dial addresses if the preshared trust is later stolen. Anyone holding it can open recorded pitches.
- That a published deployment is what is running. Public source and a public deployment pipeline show what is meant to run. They do not prove what a given host executes or what it logs outside the program.

## Open items

Nothing in this section is normative. Each item is a decision still to be made, with the options raised so far.

- [ ] The noise on the poll schedule. Exponentially distributed gaps remove any persistent phase, at the cost of longer worst-case waits than a fixed interval with jitter.
- [ ] Whether a round counts as observed only within a single poll, or may accumulate across polls while its pitches linger. The cost model assumes a single poll.
- [ ] The capture floor and flood cost a community must reach, which together set q, and whether they differ between a curated community and one with open admission.
- [ ] Whether portals must use a community as a whole, to stop the set of dropspots a peering touches from identifying it.
- [ ] How a Portal learns the authenticated manifest used by a community.
- [ ] Whether each pitcher writes to all N dropspots every round or to a span of them derived from the preshared trust and the round number.
- [ ] Pitchers that cannot accept inbound connections. The core level assumes the pitcher is dialable.
- [ ] Formal treatment: the contiguity rule and capture floors in a proof assistant, and the attacker claims in a symbolic protocol verifier.
