# Choosing the quorum

`quorum` sets `quorum_dropspot_count`
([constraints](../spec/manifest.md#constraints)) and trades three protections
against each other:

- **Capture floor** `quorum_dropspot_count`: the indices needed to present a
  recorded window to a catcher ([capture](../spec/formalism.md#capture)). Raised
  by a higher `quorum`.
- **Withholding floor** `dropspot_count - quorum_dropspot_count + 1`: the
  indices needed to withhold every window
  ([withholding](../spec/formalism.md#withholding)). Raised by a lower
  `quorum`.
- **Flood ratio**: what spreading a flood costs relative to one catcher
  reading it ([full coverage](../spec/formalism.md#full-coverage)). Raised by a
  lower `quorum`, a lower `round_quorum`, or a longer `window_rounds`.

## Worked values for 16 Dropspots

| `quorum` | Capture floor | Withholding floor |
| --- | --- | --- |
| 1/8 | 2 | 15 |
| 1/4 | 4 | 13 |
| 3/8 | 6 | 11 |
| 1/2 | 8 | 9 |
| 3/4 | 12 | 5 |

## How to choose

1. Decide which party you most need to resist: a captor of indices, a
   withholder of indices, or a flooder.
2. From [Choosing Dropspots](choosing-dropspots.md), estimate the largest group
   of indices one party could control.
3. Pick `quorum` so that group stays below the floor you need, and check the
   flood ratio it leaves.

A community that needs both floors high needs more Dropspots, since the floors
sum to `dropspot_count + 1`.
