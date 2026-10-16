# Choosing the quorum

`quorum` is the fraction of Dropspots a window's pitches must open from, and it
sets `quorum_dropspot_count` ([constraints](../spec/manifest.md#constraints)).
It trades three protections against each other:

- **Capture floor** `quorum_dropspot_count`: the indices needed to present a
  recorded window to a catcher ([capture](../spec/formalism.md#capture)). Raised
  by a higher `quorum`.
- **Withholding floor** `dropspot_count - quorum_dropspot_count + 1`: the
  indices needed to withhold every round
  ([withholding](../spec/formalism.md#withholding)). Raised by a lower
  `quorum`.
- **Flood ratio** about `ln(1 / quorum)`: what spreading a flood costs
  relative to one catcher reading it, with full coverage
  ([full coverage](../spec/formalism.md#full-coverage)). Raised by a lower
  `quorum`.

The two floors always sum to `dropspot_count + 1`.

## Worked values for 16 Dropspots

| `quorum` | `quorum_dropspot_count` | Capture floor | Withholding floor | Flood ratio |
| --- | --- | --- | --- | --- |
| 1/8 | 2 | 2 | 15 | 2.08 |
| 1/4 | 4 | 4 | 13 | 1.39 |
| 3/8 | 6 | 6 | 11 | 0.98 |
| 1/2 | 8 | 8 | 9 | 0.69 |
| 3/4 | 12 | 12 | 5 | 0.29 |

## How to choose

1. Decide which party you most need to resist: a captor of indices, a
   withholder of indices, or a flooder.
2. From [Choosing Dropspots](choosing-dropspots.md), estimate the largest group
   of indices one party could control.
3. Pick `quorum` so that group stays below the floor you need, and check the
   flood ratio it leaves.

A community that needs both floors high needs more Dropspots, since their sum
is fixed at `dropspot_count + 1`.
