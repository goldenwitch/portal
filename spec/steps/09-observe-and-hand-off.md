# Step 9: Observe and hand off

The catcher decides which rounds it has observed, follows runs of contiguous
rounds within each publication, and hands off once a run is long enough. It
does not care what a round's number is, only whether the rounds it collects
are contiguous.

## Who

A catcher.

## Settings

| Setting | Scope | Used for |
| --- | --- | --- |
| q and N | Community | The quorum, ceil(q x N) |
| G, gap limit | Community | Contiguity |
| P, contiguous rounds | Community | When to hand off |

## Requirements

**Observed rounds**

- The quorum is ceil(q x N) distinct Dropspots. A round is observed when the
  catcher has opened its pitch from at least a quorum of distinct Dropspots.
- Pitches count together only when their verified publication, round number,
  witnessed time, `B`, and `KM` agree. A second pitch from the same index for
  the same round adds no evidence.

**Runs**

- Each publication is an independent axis. Round numbers are compared only
  within one publication.
- Per publication, the catcher keeps a set of runs. An observed round extends
  the run it follows under the contiguity rule below; otherwise it starts a new
  run of length one. It never breaks or discards another run, so lingering
  pitches of earlier rounds can only form or extend old runs.
- The catcher drops a run once its last witnessed time is more than G behind
  the newest witnessed time it has observed from that pitcher, across all of
  the pitcher's publications. Both times come from the pitcher's clock, and
  this pruning bounds the catcher's state.

**Contiguity**

An observed round extends a run only if all of these hold:

1. it belongs to the run's publication, and its round number is exactly one
   more than the run's last round;
2. its witnessed time is later than the run's last witnessed time;
3. the difference between those two witnessed times is at most G.

Both times come from the pitcher's clock, so no clocks need to agree.

**Handoff**

When a run reaches P rounds, `PortalSession::discover` returns an
`AuthenticatedDiscovery` for the most recent pitch in the run, carrying its
`B`, `KM`, round and witnessed-time evidence, and the verified pitcher policy.
If several runs reach P together, the one whose most recent pitch has the
latest witnessed time goes first. The handoff does not establish that the
pitcher is reachable and does not authorize a tunnel; a stale run's knock
nonce fails at [step 10](10-knock.md).

## Hands on

One `AuthenticatedDiscovery`, to [step 10](10-knock.md).

## Source

[Dropspot core specification](../../proposals/Dropspot%20core%20specification.md):
Catcher behaviour (Observed rounds, Contiguity, Discovery handoff).

## Pending

- Whether a round counts as observed only within a single poll or may
  accumulate across polls. The cost model assumes a single poll.
- What P is for, stated in a form that can be checked.
