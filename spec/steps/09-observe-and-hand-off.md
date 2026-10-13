# Step 9: Observe and hand off

The catcher decides which rounds it has observed, follows runs of contiguous
rounds within each publication, and hands off once a run is long enough. It
does not care what a round's number is, only whether the rounds it collects
are contiguous.

## Who

A catcher.

## Settings

| Setting | Used for |
| --- | --- |
| `quorum_dropspot_count` | The quorum |
| `round_gap_limit_ms` | Contiguity |
| `required_contiguous_rounds` | Discovery handoff and readiness proof |

## Requirements

**Observed rounds**

- The quorum is `quorum_dropspot_count` distinct Dropspots. A round is
  observed when the catcher has opened and verified at least that many
  distinct index-specific `knock_material` shares for the round, and those
  shares reconstruct its `knock_material`.
- Pitches count together only when their verified publication, round number,
  witnessed time, and `bootstrap` agree. Each Dropspot index contributes at most one
  share for a round; a duplicate from the same index adds no evidence.
- A catcher MAY combine the shares of one round gathered across several polls.
  The [discovery formalism](../formalism.md) counts one poll, so its round
  success is a lower bound.

**Runs**

- Each publication is an independent axis. Round numbers are compared only
  within one publication.
- Per publication, the catcher keeps a set of runs. An observed round extends
  the run it follows under the contiguity rule below; otherwise it starts a new
  run of length one. It never breaks or discards another run, so lingering
  pitches of earlier rounds can only form or extend old runs.
- The catcher drops a run once its last witnessed time is more than
  `round_gap_limit_ms` behind the newest witnessed time it has observed from
  that pitcher, across all of the pitcher's publications. Both times come from
  the pitcher's clock, and this pruning bounds the catcher's state.

**Contiguity**

An observed round extends a run only if all of these hold:

1. it belongs to the run's publication, and its round number is exactly one
   more than the run's last round;
2. its witnessed time is later than the run's last witnessed time;
3. the difference between those two witnessed times is at most
   `round_gap_limit_ms`.

Both times come from the pitcher's clock, so no clocks need to agree.

**Handoff**

When a run reaches `required_contiguous_rounds` rounds,
`PortalSession::discover` returns an `AuthenticatedDiscovery` for the most
recent pitch in the run, carrying the run's `bootstrap` and its `run_block`:
one record per round of the run, holding the round number and the
`knock_material` reconstructed for it
([encoding](../encoding.md#run-block)). The catcher sends the `run_block`
during [step 12](12-authorize-and-agree-time.md), and the pitcher MUST verify
it before the session becomes ready. Only a catcher that opened a quorum of
each round's pitches can know that round's `knock_material`, so the block
proves the catcher consumed every round of the run. It does not show which
physical Dropspots delivered them; Dropspots provide no trusted read
receipts. The catcher dials an address in `bootstrap`, uses the nonce from
the final `knock_material` for the knock, and verifies the reply with that
`knock_material`'s round key ([step 10](10-knock.md)).
If several runs reach `required_contiguous_rounds` together, the one whose
most recent pitch has the latest witnessed time goes first. The handoff does
not establish that the pitcher is reachable and does not authorize a tunnel;
a stale run's knock nonce fails at [step 10](10-knock.md).

## Hands on

One `AuthenticatedDiscovery`, to [step 10](10-knock.md).
