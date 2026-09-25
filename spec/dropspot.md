# Portal Dropspot contract

This document specifies Dropspot storage and transport, and the pitcher and
catcher rendezvous behavior implemented by the `portal` Dropspot module and its
transport adapters. It adopts the
[Dropspot core specification](../proposals/Dropspot%20core%20specification.md)
and the [Dropspot binding proposal](../proposals/Dropspot%20binding%20proposal.md).
The storage model is transport-neutral; wire formats belong to the adapter that
carries the Dropspot operations.

## Dropspot storage

A Dropspot holds exactly M slots of exactly S bytes each, where M and S are
[community parameters](#community-parameters). It offers two operations, write
and read, and nothing else.

- Every slot starts as bytes drawn from secure entropy, so a never-written slot
  cannot be told apart from a written one.
- A write carries exactly S bytes and replaces one slot. The Dropspot chooses
  the slot uniformly at random from all M slots, including a slot written a
  moment ago. The write names no slot, the caller cannot influence the choice,
  and the response carries nothing about which slot was replaced.
- Uniform choice holds for every M. A selector that reduces entropy modulo M
  rejects samples that would bias the result.
- A read returns all M slots in slot order and nothing else: no revision,
  timestamp, occupancy, or other per-slot metadata.
- Neither operation requires the caller to identify itself. Requests carry no
  credential or authorization header.
- A Dropspot never decrypts or validates slot contents, and it emits no logs,
  telemetry, or diagnostics of any kind.

Deterministic slot selectors are test fixtures only.

## Slot assignment and flood asymmetry

Each Dropspot is asymmetric to flood if and only if it assigns slots randomly.
Because a write cannot target a slot, a flooder who wants to displace a pitch
must overwrite broadly, while a pitcher needs one write per Dropspot per round.
If slot choice were deterministic, caller-supplied, or predictable from request
contents, one adversarial write per honest write would suffice and the
asymmetry would vanish.

The [core specification's relations](../proposals/Dropspot%20core%20specification.md#parameters)
quantify this: survival of a pitch between write and read (relation 1),
feasibility of the quorum (relation 2), the capture and withholding floors
(relation 3), and the flood cost (relations 7 and 8). The quorum width q trades
capture against flooding and is chosen through those relations; no fixed value
of q is assumed.

Random assignment also means a pitcher may overwrite its own earlier pitch on
the same Dropspot. Overwrites are expected: a pitch replaced before any catcher
reads it is lost, and the pitcher's next round serves as the retry.

The fixed slot size keeps each Dropspot an opaque kernel: every write and every
stored slot looks the same, and a flooder's writes are indistinguishable from
honest ones except by count. It also bounds read cost: one read is M x S bytes
and one poll is N x M x S bytes.

## Community parameters

Every portal and Dropspot in a community uses identical values for the
community's parameters: the ordered list of N Dropspots, slots per Dropspot M,
slot size S, quorum width q, contiguous rounds P, round period T, gap limit G,
mean poll interval L, the poll noise, and the dial-address limit. A value that differs between users is
a fingerprint, so none of them is a per-user, per-channel, or per-grant
setting. Their bounds and relations are those of the core specification.

A Dropspot's index is its position in the community's list. An index has
meaning only within one community. The list, like every community parameter,
is fixed when the community is minted.

The values come from the community's manifest, as proposed in the
[Community manifest proposal](../proposals/Community%20manifest%20proposal.md).
Until the manifest exists, the reference community fixes N = 16, M = 16, and
S = 65536. Its q, P, T, G, L, poll noise, and dial-address limit are pending.

## Transport

The native `portal-dropspot-server` adapter carries each Dropspot over
QUIC/HTTP/3 with TLS 1.3 and ALPN `h3`, the same stack the direct tunnel uses.
Its listener presents a certificate that callers do not verify: the Dropspot is
hostile storage by contract, so authenticating it would add nothing. It
requests no client certificate, and resumption and 0-RTT are disabled.

Each request is addressed to one Dropspot index:

```text
POST /dropspot/v1/{index}/write
POST /dropspot/v1/{index}/read
```

Responses are:

- write success: `204 No Content`;
- write over the slot size: `413 Payload Too Large`;
- write below the slot size: `400 Bad Request`;
- read: `200 OK` with a body of exactly M x S bytes, the slots in slot order;
- an index outside the community, or one the process does not serve:
  `400 Bad Request`;
- unsupported method or operation: `405 Method Not Allowed`.

The read body has no framing: its length is fixed by M and S, and a catcher
rejects any other length. Network metadata (caller addresses, timing, request
sizes) is visible to the Dropspot and to the path; the Dropspot's guarantee is
that it learns no identity, channel, or pitch content.

## Community configuration

`DropspotServerTarget::new` rejects an empty id or address.
`DropspotCommunityConfig::new` requires exactly N server targets, one per
index in list order, and rejects duplicate server ids. Each target is one
Dropspot and one fault domain: it owns its listener and storage state.
Production exposure uses `portal-dropspot-reference` processes, each serving
one assigned index; storage injection belongs to internal transport tests.

`well_known_host` accepts either a canonical DNS name (the
[provisioning grammar](authentication.md#provisioned-profile), lowercase only)
or an IP literal (dotted IPv4 or bracketed IPv6) and expands one origin to N
logical targets named `dropspot-00` onward on port 80. Whitespace, scheme,
userinfo, port, path, query, fragment, and trailing dots are rejected with a
typed error. `well_known_host_at` provides an explicit port. DNS names are
resolved and used as the QUIC SNI; IP literals are used directly as the connect
address with the fixed unverified SNI `dropspot.invalid`. Targets expanded from
one origin share one host and one fault domain, so the capture and
withholding floors count them as a single Dropspot; one origin suits local and
test deployments only.

One logical Dropspot request has a single five-second deadline shared by DNS
resolution, every sequential address QUIC connect attempt, HTTP/3 request setup,
and response collection. A deadline error names the phase in which it expired.
The Dropspot community provides discovery storage; tunnel certificate
validation and QUIC/HTTP/3 authentication belong to the direct Portal tunnel.

## Pitcher

A pitcher emits one round every T for as long as its publication is active,
and never reads a Dropspot.

- Round numbers strictly increase. Each round's witnessed time, taken from the
  pitcher's own clock, strictly increases with them.
- In each round the pitcher seals one pitch per Dropspot, bound to that
  Dropspot's index as the [pitch profile](authentication.md#pitch)
  specifies, and writes it once to that Dropspot from one source address.
- All N writes of a round are launched in parallel. Writes are fire and forget:
  the pitcher never retransmits a round, and per-write outcomes are telemetry.
- Emission stops when the publication retires.

`PortalSession::announce` registers the publication, starts emission, and
completes at the dispatch boundary of the first round. The
[publication and replay lifetime](authentication.md#publication-and-replay-lifetime)
defines publication ownership and retirement.

## Catcher

A catcher polls every Dropspot on a schedule that depends on nothing it reads,
and never writes a Dropspot.

**Polling**

- A poll reads every Dropspot in the community. The N reads of a poll are
  launched in parallel.
- Poll timing follows the community's schedule: a mean interval of L with the
  community's noise applied. It does not depend on the content of any slot, on
  any pitcher's timing, or on whether the catcher has found what it wants.
- Polling continues unchanged after a discovery handoff and any subsequent
  dial. The poller belongs to the discovery provider, not to one `discover`
  call, so returning a handoff does not stop it.
- A failed read is not retried outside the schedule; the next poll serves as
  the retry.

**Opening**

- The catcher opens every slot of a read using the index the read was
  addressed to, never an index taken from the response. Opening and
  verification follow the [pitch profile](authentication.md#pitch).
  A slot that fails to open is ignored, and failure carries no meaning.

**Observed rounds**

- The quorum is ceil(q x N) Dropspots. A round is observed when the catcher has
  opened that round's pitch from at least a quorum of distinct Dropspots.
- Pitches of one round count together only when their verified round number,
  witnessed time, bootstrap, and knock material agree.
- Per pitcher, the catcher keeps the highest round it has observed and ignores
  any pitch whose round number is not higher.
- Buffered pitches of rounds not yet observed are bounded by the profile's
  `max_buffered_discovery_candidates`. Exhaustion returns `CapacityExceeded`;
  buffered pitches are never evicted silently.

**Contiguity**

An observed round extends the pitcher's run only if its round number is exactly
one more than the previous observed round, its witnessed time is later than the
previous observed round's witnessed time, and the difference between those two
times is at most G. Both times come from the pitcher's clock, so no clocks need
to agree. The first observed round starts a run of length one, and any observed
round that fails the rule starts a new run of length one.

**Discovery handoff**

When a run reaches P rounds, `PortalSession::discover` returns an
`AuthenticatedDiscovery` for the most recent pitch in the run, carrying its
bootstrap, knock material, and the verified peer policy. The handoff does not
establish that the pitcher is reachable or authorize a tunnel; the
[knock](tunnel.md#direct-contact) and the tunnel handshake do.

## Pending decisions

These follow open items of the core specification and are not yet decided:

- whether a round counts as observed only within a single poll or may
  accumulate across polls (the cost model assumes a single poll);
- the distribution of the poll noise;
- the reference community's q, P, T, G, L, and poll noise values.

The executable proof is in `portal/src/dropspot.rs`, `portal/src/quorum.rs`,
`portal/src/transport/`, and `portal-dropspot-reference/tests/community_e2e.rs`.
