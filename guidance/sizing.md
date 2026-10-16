# Sizing slots, rounds, and polls

## What each party spends

| Party | Cost |
| --- | --- |
| Pitcher | `dropspots_written_per_round x slot_size_bytes` bytes written per round |
| Catcher | `dropspots_read_per_poll x slots_per_dropspot x slot_size_bytes` bytes read per poll |
| Each Dropspot | `catchers x (dropspots_read_per_poll / dropspot_count) x slots_per_dropspot x slot_size_bytes` bytes sent per poll |

These are the [costs](../spec/formalism.md#costs). With 16 Dropspots written
and read, 16 slots per Dropspot, and 64 KiB slots, a pitcher writes 1 MiB per
round and a catcher reads 16 MiB per poll.

## `dropspots_written_per_round` and `dropspots_read_per_poll`

A round is observed only from Dropspots the pitcher wrote and the catcher
read, and that overlap averages
`dropspots_written_per_round x dropspots_read_per_poll / dropspot_count`
([round success](../spec/formalism.md#round-success)). Larger values raise
round success and each party's cost; smaller ones show each Dropspot a
smaller, random share of each portal's rounds and polls. When both equal
`dropspot_count`, every round's overlap is the whole list
([full coverage](../spec/formalism.md#full-coverage)).

## Survival under load

Every write replaces a random slot, whoever sends it, so each later write
leaves a pitch in place with probability `1 - 1 / slots_per_dropspot`
([survival](../spec/formalism.md#survival)). The writes between a pitch and
the next read come from the community's pitchers, other communities using the
same Dropspots, and flooders alike, so the community sets the terms of
survival through `slots_per_dropspot`, `dropspots_written_per_round`, and
`round_period_ms`, and each catcher through how fast its polls complete,
while the load itself comes from the commons.

## `slots_per_dropspot`

More slots raise survival. They raise the cost of a spread flood and the
catcher's read cost in the same proportion, so with full coverage their ratio
stays at about `ln(1 / quorum)`
([full coverage](../spec/formalism.md#full-coverage)). `slots_per_dropspot`
sets the absolute price of flooding for a given `quorum`.

## `slot_size_bytes`

`slot_size_bytes` must hold one sealed pitch
([step 5](../spec/steps/05-seal-pitches.md)). Every byte cost above scales
with it, the flooder's included, so smaller slots make the community cheaper
for everyone.

## `round_period_ms` and `knock_lifetime_ms`

- A pitcher writes one round every `round_period_ms`.
- A catcher polls back to back, so a faster link reads pitches sooner,
  raising survival, and raises each Dropspot's egress.
- `knock_lifetime_ms` is how long after its last round a window still answers
  a knock ([step 10](../spec/steps/10-knock.md)). It should cover how long
  the window's pitches linger in slots plus the catcher's journal delay;
  longer costs the pitcher about `knock_lifetime_ms / round_period_ms` more
  HMACs for every datagram it reads.

## `window_rounds` and `round_quorum`

- A window spans `window_rounds` rounds, and its key needs pitches from
  `round_quorum_count` distinct rounds of it as well as
  `quorum_dropspot_count` distinct Dropspots
  ([step 4](../spec/steps/04-publish.md)). The two quorums tune
  independently: width across Dropspots, length across rounds.
- A window reaches at most `dropspots_written_per_round x window_rounds`
  Dropspots, so a larger `quorum_dropspot_count` never completes.
- Each pitch carries a share of every window that covers its round, so
  `slot_size_bytes` should hold a round of `window_rounds` window shares at
  `dial_address_limit` addresses ([step 5](../spec/steps/05-seal-pitches.md)).
  A round that does not fit writes nothing.
