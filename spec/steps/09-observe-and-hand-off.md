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
recent pitch in the run, carrying its `knock_material_share_block` and the verified
pitcher policy. The block contains exactly `required_contiguous_rounds`
consecutive round records ending at the run's final round. Each record
contains `quorum_dropspot_count` distinct index-bound sealed pitches, their
opened contents, and
proof that the catcher correctly opened each pitch with its provisioned
decryption key. The final record supplies `bootstrap` and reconstructs the
`knock_material` used for the
knock. The catcher sends this single block during
[step 12](12-authorize-and-agree-time.md); the pitcher MUST verify it before
the session becomes ready. A knock or pitch signatures alone do not prove
decryption. The block proves correct opening of the included pitches, not that
a particular physical Dropspot delivered them; Dropspots provide no trusted
read receipts. The catcher dials an address in `bootstrap`, uses the nonce
from the final reconstructed `knock_material` for the knock, and verifies the
reply with that `knock_material`'s
round key ([step 10](10-knock.md)).
If several runs reach `required_contiguous_rounds` together, the one whose
most recent pitch has the latest witnessed time goes first. The handoff does
not establish that the pitcher is reachable and does not authorize a tunnel;
a stale run's knock nonce fails at [step 10](10-knock.md).

## Hands on

One `AuthenticatedDiscovery`, to [step 10](10-knock.md).

## Pending

- Whether a round counts as observed only within a single poll or may
  accumulate across polls. The cost model assumes a single poll.
