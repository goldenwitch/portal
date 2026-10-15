# Discovery formalism

This document gives the closed forms that price discovery: whether a round is
observed, how long a rendezvous takes, what flooding, withholding, and capture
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
| $q$ | `quorum`, the manifest's fraction |
| $Q$ | `quorum_dropspot_count`, $\lceil qN \rceil$: distinct Dropspots a round's pitch opens from |
| $T$ | `round_period_ms` |
| $L$ | The time one read takes, so a catcher reads R Dropspots, one poll, every L |
| $P$ | `required_contiguous_rounds` |
| $K$ | Writes landing on one Dropspot in one poll interval |
| $A$ | Open publications writing to these Dropspots, across every community |
| $B$ | Dropspots a flooder denies |
| $C$ | Dropspots one adversary holds |

## Model

- Every write replaces a slot chosen uniformly at random, independently of
  every other write, and no writer can tell which slots hold pitches.
- Honest writes spread evenly across the N Dropspots, because every selection
  is uniform. A flooder chooses its own allocation.
- A round counts from the catcher's first poll after the round's writes.
  Pitches that linger into later polls add observations, so each success
  probability below is a lower bound.
- K counts every write in one poll interval, which bounds the writes landing
  between a pitch and the read that finds it.
- Rounds are independent: each draws fresh selections and meets fresh load.

## Survival

A pitch still holds its slot after K later writes with probability

```math
p(K) = \left(1 - \frac{1}{M}\right)^{K} \approx e^{-K/M}
```

## Round success

The number of the pitcher's Dropspots that the catcher reads in its poll is
$X \sim \mathrm{Hypergeometric}(N, W, R)$, written as (population, marked,
drawn):

```math
\Pr[X = x] = \frac{\binom{W}{x}\binom{N-W}{R-x}}{\binom{N}{R}}, \qquad \mathbb{E}[X] = \frac{WR}{N}
```

Each of those x Dropspots still holds the pitch with probability p, and the
round is observed when at least Q do:

```math
s = \sum_{x} \Pr[X = x] \sum_{y=Q}^{x} \binom{x}{y} p^{y} (1-p)^{x-y}
```

## Runs and latency

The first P rounds a catcher watches all succeed with probability $s^P$. The
number of rounds J until the first run of P successes has

```math
\mathbb{E}[J] = \frac{1 - s^{P}}{(1 - s)\, s^{P}}
```

for $0 < s < 1$, and $J = P$ when $s = 1$.

The time from the first round the catcher can observe to the handoff is

```math
D = (J - 1)\,T + V + \delta
```

where V is the wait from the final round's writes to the catcher's next poll,
and δ is the read: its request round trip, the transfer of $R M S$ bytes, and
$R M$ trial openings. Each read loop reads again as soon as a read ends,
so at a uniform phase $V \sim \mathrm{Uniform}(0, L)$. Since $J \ge P$, a handoff comes no
sooner than $(P - 1)\,T$ after the first round the catcher observes.

## Load

An open publication writes a given Dropspot with probability $W/N$ per round,
so honest writes per Dropspot per poll interval are

```math
K_h = A \cdot \frac{W}{N} \cdot \frac{L}{T}
```

A publication whose catcher is watching stays open for about J rounds. With
rendezvous completing at rate λ across every community on these Dropspots, and
$A_w$ publications waiting for a catcher that is elsewhere,

```math
A = \lambda\, \mathbb{E}[J]\, T + A_w
```

## Flooding

A flooder adds $F_i$ writes per poll interval to Dropspot i, which then holds a
pitch with probability $p_i = p(K_h + F_i)$. Lowering a Dropspot from the
honest survival $p_h = p(K_h)$ to $p_i$ takes

```math
F(p_i) = \frac{\ln(p_h / p_i)}{\ln\!\left(\frac{M}{M-1}\right)} \approx M \ln\frac{p_h}{p_i}
```

The flood writes $\Phi = \sum_i F_i$ writes, or $\Phi S$ bytes, per poll
interval. Its cost at a target $s_f$ is the smallest $\Phi$ whose allocation
holds round success at $s_f$.

Two-level allocations hold B Dropspots at $p_d$ and the rest at $p_0$. Among
the x Dropspots of the overlap, the number at $p_d$ is
$H \sim \mathrm{Hypergeometric}(N, B, x)$, and

```math
s = \sum_{x} \Pr[X = x] \sum_{h} \frac{\binom{B}{h}\binom{N-B}{x-h}}{\binom{N}{x}} \sum_{y=0}^{h} \binom{h}{y} p_d^{\,y} (1-p_d)^{h-y} \Pr\!\left[\mathrm{Binomial}(x-h,\, p_0) \ge Q - y\right]
```

```math
\Phi = B\, F(p_d) + (N - B)\, F(p_0)
```

They contain the flooder's two strategies:

- **Spread**: $B = 0$ and every Dropspot at the same $p_0 = p_f$.
- **Deny**: B whole Dropspots at a residual $p_d$ near 0 and the rest at
  $p_0 = p_h$. Denied Dropspots act as withheld ones, bought with writes.

Their costs cross at a critical point in $N$, $W$, $R$, $Q$, $M$, and $s_f$.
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

A catcher completes a rendezvous in any P consecutive successful rounds, so
denial lasts only as long as the flood. Holding success at $s_f$ for a time D
costs $\Phi S\, D / L$ bytes, and the catcher still completes within D with
probability at least

```math
1 - \left(1 - s_f^{P}\right)^{\lfloor D / (P T) \rfloor}
```

A pause in the flood of about $(P - 1)\,T + L$ returns a watching catcher to
$p_h$ for a whole run.

## Withholding

An adversary holding C Dropspots drops everything they hold. Among the x
Dropspots of the overlap, the honest count H is hypergeometric, and

```math
s_w = \sum_{x} \Pr[X = x] \sum_{h} \frac{\binom{N-C}{h}\binom{C}{x-h}}{\binom{N}{x}} \sum_{y=Q}^{h} \binom{h}{y} p^{y} (1-p)^{h-y}
```

## Capture

Replaying a recorded round needs Q Dropspots that the adversary holds, that
the pitcher wrote in the recorded round, and that the catcher reads in the
current poll. The adversary's Dropspots the pitcher wrote number
$U \sim \mathrm{Hypergeometric}(N, C, W)$, and those the catcher then reads
number $Z \mid U = u \sim \mathrm{Hypergeometric}(N, u, R)$:

```math
c = \Pr[Z \ge Q]
```

A replayed run of P rounds succeeds in one attempt with probability about
$c^{P}$, and each poll is an attempt.

## Costs

| Party | Cost |
| --- | --- |
| Pitcher | $W S$ bytes written per round |
| Catcher | $R M S$ bytes read and $R M$ trial openings per poll |
| Each Dropspot i | $\text{catchers} \cdot \frac{R}{N} \cdot \frac{M S}{L}$ bytes per second sent; $\left(K_h + F_i\right) \frac{S}{L}$ bytes per second received |

## Full coverage

With $W = R = N$, the overlap is all N Dropspots:

- Round success is $\Pr[\mathrm{Binomial}(N, p) \ge Q]$, and $N p$ Dropspots
  hold the pitch on average.
- Withholding needs $C \ge N - Q + 1$ and capture needs $C \ge Q$. The capture
  floor rests on [Dropspot binding](steps/05-seal-pitches.md). The two floors
  sum to N + 1, so raising q raises the capture floor and lowers the
  withholding floor.
- A pitcher writes $N S$ bytes per round, a catcher reads $N M S$ bytes per
  poll, and each Dropspot sends $\text{catchers} \cdot M S / L$ bytes per
  second, whatever N is.
- Spread with $p_f$ at which $N p_f = Q$, so $p_f \approx q$, costs
  $\Phi \approx \left(\ln\frac{1}{q} - \frac{K_h}{M}\right) N M$ writes per poll
  interval: about $\ln(1/q)$ times one catcher's reads and about
  $\ln(1/q)\, M\, T / L$ times one pitcher's writes, whatever N, M, and S are.
- Deny needs $B \ge N - Q + 1$ whole Dropspots, costing
  $\Phi \approx (N - Q + 1)\, M \ln\frac{p_h}{p_d}$ writes per poll interval.
  The flooder pays the cheaper of the two.
