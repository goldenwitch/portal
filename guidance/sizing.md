# Sizing slots, rounds, and polls

## What each party spends

The [costs](../spec/formalism.md#costs) give each party's spend. With 16
Dropspots written and read, 16 slots per Dropspot, and 64 KiB slots, a pitcher
writes 1 MiB per round and a catcher reads 16 MiB per poll.

## `dropspots_written_per_round` and `dropspots_read_per_poll`

Larger values raise [window success](../spec/formalism.md#window-success) and
each party's cost; smaller ones show each Dropspot a smaller, random share of
each portal's rounds and polls. `dropspots_written_per_round` equal to
`dropspot_count` is [full coverage](../spec/formalism.md#full-coverage).

## Survival under load

A pitch's [survival](../spec/formalism.md#survival) falls with every write its
Dropspot takes, whoever sends it ([flooding](../spec/trust.md#flooding)). The
community sets the terms of survival through `slots_per_dropspot`,
`dropspots_written_per_round`, and `round_period_ms`, which is also how often
a catcher polls, while the load itself comes from the commons.

## `slots_per_dropspot`

More slots raise survival. They raise the cost of a spread flood and the
catcher's read cost in the same proportion, so with full coverage their ratio
barely depends on them
([full coverage](../spec/formalism.md#full-coverage)). `slots_per_dropspot`
sets the absolute price of flooding for given quorums.

## `slot_size_bytes`

`slot_size_bytes` should hold a round of `window_rounds` window shares at
`dial_address_limit` addresses ([step 5](../spec/steps/05-seal-pitches.md)),
since a round that does not fit writes nothing
([step 4](../spec/steps/04-publish.md#round)). Every byte cost above scales
with it, the flooder's included, so smaller slots make the community cheaper
for everyone.

## `round_period_ms` and `knock_lifetime_ms`

- A catcher polls once every `round_period_ms`
  ([step 7](../spec/steps/07-poll.md)), so a shorter period reads pitches
  sooner, raising survival, and raises what each pitcher writes, each catcher
  reads, and each Dropspot sends.
- A read no Dropspot answers stays in flight for `request_deadline_ms`, so a
  catcher holds up to
  `dropspots_read_per_poll x ceil(request_deadline_ms / round_period_ms)`
  reads at once.
- `knock_lifetime_ms` ([step 10](../spec/steps/10-knock.md#answering)) should
  cover how long the window's pitches linger in slots plus the catcher's
  journal delay; longer costs the pitcher about
  `knock_lifetime_ms / round_period_ms` more MACs for every datagram it reads.

## `window_rounds` and `round_quorum`

- `quorum` and `round_quorum` tune independently
  ([step 4](../spec/steps/04-publish.md#window)): width across Dropspots,
  length across rounds.
- A window reaches at most `dropspots_written_per_round x window_rounds`
  Dropspots, so a larger `quorum_dropspot_count` never completes.
