# Dropspot core specification

2026-09-21 · @Someone

## Scope and status

This document specifies the core level of the dropspot rendezvous: two portals that already share trust find each other through untrusted shared endpoints, without announcing who they are and without either side accepting unauthenticated traffic.

It records only what has been decided. Every tunable number is given as a bound or a relation, not a value. Anything undecided is listed under Open items and carries no normative weight.

The words MUST, MUST NOT, SHOULD and MAY are used as in RFC 2119.

Three conformance levels are planned. This document covers the first.

| Level | Adds | Status |
| --- | --- | --- |
| Core | Two-operation dropspots, pitcher, catcher, dial | Specified here |
| Paid | Tokens redeemed per write, public pool of dropspots | Not specified |
| Audited | Watchdogs, signed journal heads | Not specified |

The core level stays valid on its own. A community MAY run at core level permanently, for example on an internal network.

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
    C->>P: knock
    P->>C: reply proving the round key
    Note over P,C: tunnel starts
```

The pitcher only ever writes to dropspots and the catcher only ever reads from them. The two meet directly only at the dial.

## Terms

| Term | Meaning |
| --- | --- |
| Dropspot | A shared endpoint holding a fixed number of equal-sized slots. Formerly called a board. |
| Slot | One fixed-size cell of a dropspot. It always holds bytes that look like noise. |
| Community | A set of N dropspots that share one set of parameters. |
| Portal | An endpoint of the tunnel being set up. A portal acts as a pitcher or a catcher for a given peering. |
| Pitcher | The portal that wants to be found. It writes to dropspots and never reads them. |
| Catcher | The portal that looks for a pitcher. It reads dropspots and never writes to them. |
| Pitch | One sealed message from a pitcher, exactly one slot in size. |
| Round | One numbered emission by a pitcher: the same round's pitch written once to every dropspot in the community. |
| Poll | One read of every slot of every dropspot in the community by a catcher. |
| Observed round | A round whose pitch the catcher has opened from at least a quorum of dropspots. |
| Contiguous run | A sequence of observed rounds that satisfies the contiguity rule. |
| Knock | The first packet a catcher sends directly to a pitcher. |
| Preshared trust | Whatever key material the two portals hold in advance. Its form is an open item. |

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

## Community parameters

Every portal using a community MUST use the same values for that community's parameters. A value that differs between users is a fingerprint, so none of them is a per-user setting.

The parameters are: the list of N dropspots, slots per dropspot M, slot size S, quorum width q, contiguous rounds P, round period, gap limit, and the catcher poll schedule. Their bounds are in the Parameters section.

Multiple communities are expected, run by different people. A reference community will be hosted alongside this specification, with its source, deployment pipeline and deployed locations public. How a community publishes its parameters, and how changes to them roll out, are open items.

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
| Round number | Strictly increasing for a given pitcher. |
| Witnessed time | The pitcher's own clock at the moment of writing. No agreement with any other clock is assumed. |
| Dial addresses | One or more addresses where the pitcher can be reached. They MUST be literal IP addresses and ports, never names that need resolving. |
| Round key | Key material the pitcher will prove possession of in its reply to a knock. |
| Knock nonce | A fresh value that a knock for this round must be bound to. |

A catcher finds pitches by trying to open every slot it reads. A slot that fails to open is ignored, and failure carries no meaning.

## Pitcher behaviour

A pitcher emits one round per round period for as long as it wants to be found, and never reads anything back.

- In each round the pitcher MUST write that round's pitch once to every dropspot in the community.
- Writes are fire and forget. The pitcher MUST NOT retransmit a round. If a round is lost, the next round takes its place.
- The pitcher MUST NOT read from any dropspot. No input from a dropspot ever reaches the pitcher, so a hostile dropspot has no channel into it.
- Round numbers MUST strictly increase. Witnessed times MUST strictly increase with them.
- The pitcher MUST remember each knock nonce it has issued until that nonce is older than the gap limit by the pitcher's own clock, and MUST accept each nonce at most once.

A dropspot sees the network address a pitcher writes from, and can associate that address with the bytes written. This is accepted at core level.

## Catcher behaviour

A catcher reads everything on a schedule that depends on nothing it sees, and dials only after P contiguous observed rounds.

**Polling**

- Each poll MUST read every slot of every dropspot in the community.
- The catcher MUST NOT write to any dropspot.
- Poll timing MUST follow the community's schedule, with the community's noise applied, so that every catcher looks the same to a dropspot.
- Poll timing MUST NOT depend on the content of any slot, on any pitcher's timing, or on whether the catcher has found what it wants. Polling continues unchanged after a dial.

**Observed rounds**

- The quorum is ceil(q x N) dropspots.
- A round is observed when the catcher has opened that round's pitch from at least a quorum of distinct dropspots.
- Per pitcher, the catcher MUST keep the highest round number it has observed and MUST ignore any pitch whose round number is not higher. Old pitches linger on honest dropspots by chance, and this rule makes them harmless.

**Contiguity**

An observed round extends a run only if all of these hold:

1. Its round number is exactly one more than the previous observed round from that pitcher.
2. Its witnessed time is later than the previous observed round's witnessed time.
3. The difference between those two witnessed times is no more than the gap limit.

Both times in the comparison come from the pitcher's clock, so the catcher's own clock plays no part and no clocks need to agree. The first observed round from a pitcher starts a run of length one. Any observed round that fails the rule starts a new run of length one.

**Dialing**

When a run reaches P rounds, the catcher MAY dial, using the dial addresses, round key and knock nonce from the most recent round in the run.

## The dial

The dial is the first direct contact between the two portals. The pitcher stays silent to everyone who cannot prove the preshared trust, and the catcher trusts a key, never an address.

**The knock**

- The catcher MUST dial only literal IP addresses taken from a pitch. It MUST NOT perform any name lookup as part of dialing.
- The knock MUST be authenticated under keys derived from the preshared trust and MUST be bound to a knock nonce from an observed round.
- The knock MUST be bound to the destination address it is sent to, so that a captured knock is not valid at any other address.
- The knock MUST NOT contain anything in the clear that names the pitcher, the catcher or this protocol. It SHOULD be indistinguishable from random bytes.

**The pitcher's check**

- The pitcher MUST verify the knock's authentication, that its nonce was issued no longer ago than the gap limit by the pitcher's own clock, that the nonce has not been accepted before, and that the bound destination is the address the knock arrived at.
- If any check fails, the pitcher MUST NOT respond in any way.

**The reply**

- The reply MUST prove possession of the round key and MUST be bound to a fresh value carried in the knock.
- The catcher MUST abandon the dial unless a valid reply arrives. An address that produces no valid reply is treated as wrong, whatever else it sends.

**The tunnel**

The tunnel handshake begins only after a valid reply. It MUST NOT be the first thing sent, because a standard handshake names its target in a form an on-path observer can read.

## Parameters

No value is fixed here. Each parameter has hard bounds, and the relations below them constrain the choices jointly. A community picks values inside these limits.

| Symbol | Meaning | Bounds |
| --- | --- | --- |
| N | Dropspots in the community | Integer, N >= 1 |
| M | Slots per dropspot | Integer, M >= 2, and large enough to satisfy relation 2 |
| S | Slot size, equal to pitch size | 4 KiB <= S <= 64 KiB, identical across the community |
| q | Quorum width | 0.25 <= q <= 1. The quorum is ceil(q x N) |
| P | Contiguous observed rounds before dialing | Integer, P >= 1 |
| T | Round period | 0 < T < G |
| G | Gap limit between consecutive witnessed times, and knock nonce lifetime | G > T. All analysis so far used 5 minutes |
| L | Mean interval between a catcher's polls | L > 0, identical for every catcher |
| K | Writes landing on one dropspot during one mean poll interval | Derived, not chosen: active pitchers x L / T |

**Relations**

1. Survival. If at most K other writes land between a pitch and the next read of that dropspot, the pitch is still there with probability at least

```latex
\left(1 - \frac{1}{M}\right)^{K} \approx e^{-K/M}
```

2. Feasibility. The expected number of dropspots still holding a pitch MUST exceed the quorum, or rounds fail without any attacker:

```latex
N \left(1 - \frac{1}{M}\right)^{K} > \lceil qN \rceil
```

3. Capture floors. Presenting a recorded run to a catcher takes at least ceil(q x N) colluding dropspots. Blocking every round by withholding takes at least N - ceil(q x N) + 1. The two floors always sum to N + 1, so raising one lowers the other.
4. Pitcher cost is N x S bytes per round.
5. Catcher cost is N x M x S bytes per poll.
6. Dropspot egress is (number of catchers) x M x S / L bytes per second, independent of N.
7. Flood cost. The writes per round needed to keep a catcher out approach the following as N grows. At q = 0.25 the measured figure was between 1.35 and 1.63 x N x M for N from 8 to 64.

```latex
W \approx \left(\ln\frac{1}{q} - \frac{K}{M}\right) N M
```

8. A consequence of 5 and 7: flooding a community costs about ln(1/q) times what one catcher spends reading it, whatever N, M and S are. Only q changes this ratio. Against the pitcher the ratio is about ln(1/q) x M.
9. A catcher can dial no sooner than (P - 1) x T after the first round it observes.
10. A pitcher holds at most ceil(G / T) live knock nonces.

**How these were checked**

Relations 1 to 6, 9 and 10 follow directly from the definitions. Relations 7 and 8 are numerical results from a model whose implementation was compared against exact rational arithmetic, a direct Markov chain solution and a literal slot-by-slot simulation. A search over uneven flood allocations in 400 random configurations found none better for the flooder than an even split.

The model assumes that every write in a poll interval lands between the pitch and the read, that dropspots fail independently, and that a flooder cannot tell which slot holds a pitch.

## Security properties

Secrecy and authentication at core level rest on the preshared trust alone and never on any dropspot behaving well. Availability and metadata do depend on dropspots, within the limits below.

**Claimed**

- A dropspot cannot read a pitch, forge one, or alter one without detection. It can only drop, delay, withhold or re-present pitches.
- A dropspot cannot tell which slots hold pitches, whose they are, or which slot any reader cares about.
- A catcher writes nothing, so no dropspot holds anything that ties a catcher to a pitcher.
- A pitcher accepts no input from dropspots, so a hostile dropspot cannot attack it through the protocol.
- A pitcher's dial address answers only a knock that proves the preshared trust. To everyone else it is silent.
- A catcher sent to the wrong address, for example by a captured network, reveals its own network address and one opaque packet, and nothing about the pitcher.
- A recorded run re-presented later needs at least ceil(q x N) colluding dropspots, and it ends in a knock that a live pitcher rejects as stale or that reaches nobody.

**Not claimed at core level**

- Protection against flooding. Relation 8 sets the cost, and at small slot sizes that cost is within reach of a single ordinary connection. An operator MAY limit writes per network address as an operational measure.
- That a dropspot chooses slots uniformly. A dropspot could skew the choice, hold a slot indefinitely, or show different readers different contents, and nothing at this level detects it.
- Hiding that a pitcher or catcher uses a community. Dropspots see the network addresses of writers and readers and the times they appear.
- Hiding the dial. Once the tunnel is up, an observer on the path sees the two addresses connect.
- Protection of past dial addresses if the preshared trust is later stolen. Anyone holding it can open recorded pitches.
- That a published deployment is what is running. Public source and a public deployment pipeline show what is meant to run. They do not prove what a given host executes or what it logs outside the program.

## Open items

Nothing in this section is normative. Each item is a decision still to be made, with the options raised so far.

- [ ] Form of the preshared trust, and whether the pitch uses a hybrid public-key step or symmetric keys only.
- [ ] Construction of the knock and reply. A one-packet pattern in the style of Noise was suggested and not decided.
- [ ] The noise on the poll schedule. Exponentially distributed gaps remove any persistent phase, at the cost of longer worst-case waits than a fixed interval with jitter.
- [ ] Whether a round counts as observed only within a single poll, or may accumulate across polls while its pitches linger. The cost model assumes a single poll.
- [ ] What P is for. In the current model a larger P only slows the dial and lowers flood cost, so its benefit needs stating in a form that can be checked.
- [ ] An upper bound for q, and whether the right q differs between a curated community and one with open admission.
- [ ] Whether portals must use a community as a whole, to stop the set of dropspots a peering touches from identifying it.
- [ ] How a community publishes its parameters, whether pitches bind to them, and how a change of membership rolls out.
- [ ] Whether each pitcher writes to all N dropspots every round or to a span of them derived from the preshared trust and the round number.
- [ ] Pitchers that cannot accept inbound connections. The core level assumes the pitcher is dialable.
- [ ] Reserved room in the write request, the read response and the pitch payload so that later levels are additive.
- [ ] Formal treatment: the contiguity rule and capture floors in a proof assistant, and the attacker claims in a symbolic protocol verifier.
