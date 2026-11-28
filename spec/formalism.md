# Discovery formalism

This document gives the forms that price discovery: whether a window is
observed, how long a rendezvous takes, what flooding, withholding, and replay
cost, and what each party spends. Every quantity follows from the symbols
below.

## Symbols

| Symbol | Meaning |
| --- | --- |
| $N$ | `dropspot_count`: Dropspots in the community's list |
| $M$ | `slots_per_dropspot` |
| $S$ | `slot_size_bytes` |
| $W$ | `dropspots_written_per_round`, chosen uniformly at random and fresh each round |
| $R$ | `dropspots_read_per_poll`, the catcher's read loops, each reading a Dropspot chosen uniformly at random |
| $G$ | `window_rounds`: contiguous rounds in a window |
| $q$ | `quorum`, the manifest's fraction over Dropspots |
| $Q$ | `quorum_dropspot_count`, $\lceil qN \rceil$: distinct Dropspots a window needs |
| $q_r$ | `round_quorum`, the manifest's fraction over a window's rounds |
| $K$ | `round_quorum_count`, $\lceil q_r G \rceil$: distinct rounds a window needs |
| $T$ | `round_period_ms` |
| $E$ | `knock_lifetime_ms`: how long after its last round a window answers a knock |
| $L$ | The time one read takes, so each read loop reads once per poll interval L |
| $\kappa$ | Writes landing on one Dropspot in one poll interval |
| $A$ | Open publications writing to these Dropspots, across every community |
| $B$ | Dropspots a flooder denies |
| $C$ | Dropspots one adversary holds |

## Model

- Every write replaces a slot chosen uniformly at random, independently of
  every other write, and no writer can tell which slots hold pitches.
- Honest writes spread evenly across the N Dropspots, because every selection
  is uniform. A flooder chooses its own allocation.
- Each read loop picks its Dropspot afresh every poll interval, and whether a
  pitch is read before it is replaced is independent of every other pitch.
- A window counts only if the catcher reads enough of its pitches before it
  stops answering knocks, E after its last round. A pitch lingers into later
  polls, so each pitch has at least $h = \lfloor E / L \rfloor$ polls in
  which to be read.
- Windows that share no round are independent: each draws fresh selections
  and meets fresh load.

## Survival

A pitch still holds its slot after κ later writes with probability

```math
p(\kappa) = \left(1 - \frac{1}{M}\right)^{\kappa} \approx e^{-\kappa/M}
```

## Pitch observation

A given Dropspot is read in one poll interval with probability
$a = 1 - (1 - 1/N)^{R}$. A pitch survives each interval with probability $p$,
so the catcher reads it within h polls with probability

```math
\pi = a p \, \frac{1 - \left((1 - a) p\right)^{h}}{1 - (1 - a) p}
```

## Window success

A window's pitches are $G$ rounds of $W$ placements. In each round, the
catcher reads a set of the round's pitches whose size has distribution φ,
spread uniformly over the $N'$ Dropspots that can serve it. With every
Dropspot honest, $N' = N$ and

```math
\varphi(k) = \binom{W}{k} \pi^{k} (1 - \pi)^{W - k}
```

A round counts toward the length quorum when the catcher reads any of its
pitches, with probability $\sigma = 1 - \varphi(0)$. Given that it does, its
read pitches all lie in a fixed set of $t$ Dropspots with probability

```math
g(t) = \frac{1}{\sigma} \sum_{k \ge 1} \varphi(k) \frac{\binom{t}{k}}{\binom{N'}{k}}
```

and the distinct Dropspots read across $m$ such rounds number $Y_m$, by
inclusion–exclusion over subsets:

```math
\Pr[Y_m = j] = \binom{N'}{j} \sum_{i=0}^{j} (-1)^{j-i} \binom{j}{i} g(i)^{m}
```

The window is observed when at least K rounds and at least Q Dropspots count:

```math
s = \sum_{m=K}^{G} \binom{G}{m} \sigma^{m} (1 - \sigma)^{G - m} \Pr[Y_m \ge Q]
```

Every form below is this s with its own $N'$ and φ.

## Latency

The time from the first round the catcher can observe to the handoff is D. A
window needs pitches from K distinct rounds, so

```math
D \ge (K - 1)\,T + V + \delta
```

where V is the wait from the last needed round's writes to the catcher's next
read of that Dropspot, and δ is the read: its request round trip, the transfer
of $M S$ bytes, and $M$ trial openings. Windows $w, w + G, w + 2G, \ldots$
share no round, so each is observed independently with probability at least
s, by E after its last round:

```math
\Pr[D \le j G T + E] \ge 1 - (1 - s)^{j}, \qquad
\mathbb{E}[D] \le \frac{G T}{s} + E
```

## Load

An open publication writes a given Dropspot with probability $W/N$ per round,
so honest writes per Dropspot per poll interval are

```math
\kappa_h = A \cdot \frac{W}{N} \cdot \frac{L}{T}
```

A publication whose catcher is watching stays open for about D. With
rendezvous completing at rate λ across every community on these Dropspots, and
$A_w$ publications waiting for a catcher that is elsewhere,

```math
A = \lambda\, \mathbb{E}[D] + A_w
```

## Flooding

A flooder adds $F_i$ writes per poll interval to Dropspot i, which then keeps
a pitch through an interval with probability $p_i = p(\kappa_h + F_i)$.
Lowering a Dropspot from the honest survival $p_h = p(\kappa_h)$ to $p_i$
takes

```math
F(p_i) = \frac{\ln(p_h / p_i)}{\ln\!\left(\frac{M}{M-1}\right)} \approx M \ln\frac{p_h}{p_i}
```

The flood writes $\Phi = \sum_i F_i$ writes, or $\Phi S$ bytes, per poll
interval. Its cost at a target $s_f$ is the smallest $\Phi$ whose allocation
holds window success at $s_f$. Two allocations bound it:

- **Spread**: every Dropspot at the same $p_f$, costing $\Phi = N F(p_f)$.
  Window success is s with π computed at $p_f$.
- **Deny**: B whole Dropspots at a residual $p_d$ near 0, costing
  $\Phi = B F(p_d)$. Denied Dropspots act as withheld ones, bought with
  writes: window success is $s_w$ with $C = B$.

Their costs cross at a critical point in N, W, R, G, Q, K, M, E, and $s_f$.
Past it, denying whole Dropspots is the flooder's cheaper spend.

Against the parties it opposes:

```math
\frac{\text{flood}}{\text{one catcher}} = \frac{\Phi}{R M}
\qquad
\frac{\text{flood}}{\text{one pitcher}} = \frac{\Phi\, T}{W L}
```

Flood writes and honest writes are alike to a Dropspot: a flood of $\Phi$
equals the honest load of $\Phi T / (W L)$ open publications.

## Denial window

A catcher completes a rendezvous with any observed window, so denial lasts
only as long as the flood. Holding success at $s_f$ for a time D costs
$`\Phi S\, D / L`$ bytes, and the catcher still completes within D with
probability at least

```math
1 - \left(1 - s_f\right)^{\lfloor (D - E) / (G T) \rfloor}
```

A pause in the flood of about $`(K - 1)\,T + L`$ returns a watching catcher to
$p_h$ for enough rounds of one window to complete it.

## Withholding

An adversary holding C Dropspots drops everything they hold. A round's
pitches then land on $H \sim \mathrm{Hypergeometric}(N, N - C, W)$ honest
Dropspots, and the window succeeds with probability $s_w$, which is s with
$N' = N - C$ and

```math
\varphi(k) = \sum_{h} \Pr[H = h] \binom{h}{k} \pi^{k} (1 - \pi)^{h - k}
```

## Capture

An adversary holding C Dropspots can record a window's pitches there and serve
them to a later catcher. A pitch opens only at the Dropspot it was sealed for
(Step 5), so a recorded window is observed again only when the held Dropspots
the pitcher wrote cover Q Dropspots and K rounds. The adversary serves each
until it is read, so the replay succeeds with probability c, which is s with
$N' = C$ and

```math
\varphi(k) = \Pr[\mathrm{Hypergeometric}(N, C, W) = k]
```

A replayed window is no longer live, so its knock gets no reply (Step 10):
capture costs a catcher a spent knock and shows its address to the addresses
the window named, and never yields a tunnel.

Open writing replays without holding any Dropspot: anyone who read a
Dropspot's slots can write them back to it, where its pitches open again.
Without the keys it cannot tell which slots hold pitches, so replaying a
Dropspot's pitches takes writing back all M of its slots, each landing on a
random slot and surviving like any write. Replay by open writing is a flood
that carries old pitches: it costs at least M writes per replayed Dropspot per
poll interval, needs Q replayed Dropspots across K rounds of one window, and
yields what capture yields.

## Costs

| Party | Cost |
| --- | --- |
| Pitcher | $W S$ bytes written per round |
| Catcher | $R M S$ bytes read and $R M$ trial openings per poll interval |
| Each Dropspot i | $\text{catchers} \cdot \frac{R}{N} \cdot \frac{M S}{L}$ bytes per second sent; $\left(\kappa_h + F_i\right) \frac{S}{L}$ bytes per second received |

## Full coverage

With $W = N$, every round writes every Dropspot:

- A Dropspot counts toward the width quorum with probability
  $1 - (1 - \pi)^{G}$, and a round toward the length quorum with probability
  $1 - (1 - \pi)^{N}$, so on average $N(1 - (1 - \pi)^{G})$ Dropspots and
  $G(1 - (1 - \pi)^{N})$ rounds count.
- Withholding needs $C \ge N - Q + 1$, and capture needs $C \ge Q$. The capture
  floor rests on Dropspot binding (Step 5). The two floors sum to N + 1, so
  raising q raises the capture floor and lowers the withholding floor.
- A pitcher writes $N S$ bytes per round, and a catcher reads $R M S$ bytes per
  poll interval, whatever N is.
- Spread stops a window by pulling either quorum below its count, whichever
  takes less: at
  $`\pi_f \approx \max\!\left(1 - (1 - q)^{1/G},\; 1 - (1 - q_r)^{1/N}\right)`$,
  with $p_f = \pi_f / (a + \pi_f (1 - a))$ when $h$ is large, it costs
  $\Phi \approx N M \ln(p_h / p_f)$ writes per poll interval. A longer window
  or a lower quorum lowers $\pi_f$ and so raises the cost.
- Deny needs $B \ge N - Q + 1$ whole Dropspots, costing
  $`\Phi \approx (N - Q + 1)\, M \ln\frac{p_h}{p_d}`$ writes per poll interval.
  The flooder pays the cheaper of the two.
