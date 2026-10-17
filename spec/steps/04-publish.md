# Step 4: Publish

Publishing is how a portal makes itself findable. It is the writing half of
discovery, the process by which members of a group find each other through
their community's Dropspots. The portal that publishes is the pitcher of the
rendezvous: it writes to Dropspots and never reads them.

A pitcher starts a publication and emits one round every `round_period_ms`.
Each round writes one pitch to each of `dropspots_written_per_round` Dropspots
chosen at random, so every pitch lands at a coordinate: its round and its
Dropspot. A window is `window_rounds` contiguous rounds, and its key can be
rebuilt only from pitches that cover enough distinct Dropspots and enough
distinct rounds of the window, in any combination. The key unlocks the
addresses where the pitcher accepts knocks. The one idea: the key is spread
across the grid, so whichever pitches survive the noise count toward it.

## Publication

```text
publish(portal_key) -> Publication
    if max_active_publications publications are active: fail CapacityExceeded
    return Publication {
        id: publication_id_bytes of secure entropy,
        next_round: 0,
        windows: none,
        expires: now + publication_lifetime_seconds,
    }
```

- A publication is active until it expires or is retired, and MUST emit one
  round every `round_period_ms` while it is active.
- A publication MUST end before round 2^64 - `window_rounds`.

## Window

Window `w` of a publication covers its rounds `first = w - window_rounds + 1`
through `w`. Let `Q` be `quorum_dropspot_count` and `K` be
`round_quorum_count`.

```text
open_window(w, addresses) -> Window
    width  = polynomial mod ℓ of degree Q - 1, every coefficient random
    length = polynomial mod ℓ of degree K - 1, every coefficient random
    key = width(0) + length(0) mod ℓ
    return Window { w, first, width, length, key, addresses, sealed_addresses }
```

```math
\begin{aligned}
\mathtt{address\_key} &= \operatorname{HMAC\text{-}SHA256}(
  \operatorname{Scalar}(\mathtt{key}),
  \operatorname{Text}(\mathtt{"portal.window.addresses"})) \\
\mathtt{sealed\_addresses} &= \operatorname{ChaCha20\text{-}Poly1305}(
  \mathtt{address\_key}, \mathtt{nonce} = \mathrm{zero},
  \mathtt{aad} = \mathrm{empty}, \operatorname{Addresses}(\mathtt{addresses}))
\end{aligned}
```

- Each random coefficient MUST be uniformly random modulo ℓ, drawn from
  secure entropy.
- `addresses` MUST be literal IP socket addresses where the pitcher accepts
  knocks, in its order of preference.
- Values of `width` at `Q` distinct points rebuild `width(0)`, and values of
  `length` at `K` distinct points rebuild `length(0)`, by Lagrange
  interpolation at 0; fewer reveal nothing about them (Shamir, "How to Share
  a Secret", CACM 1979).
- A window's `key` is its `knock_material`. The pitcher MUST keep each
  window's `key` and `addresses`.
- Each `address_key` seals exactly once, so its zero nonce never repeats.

## Round

```text
emit(publication, addresses) -> Round
    r = publication.next_round
    publication.next_round = r + 1
    witnessed_ms = the pitcher's clock, later than the previous round's
    add open_window(r + window_rounds - 1, addresses) to publication.windows
    windows = the publication's windows whose first is at most r and w at least r, in order of w
    indices = dropspots_written_per_round distinct Dropspot indices, uniformly at random
    for each index y in indices:
        pitch[y] = { publication.id, r, witnessed_ms,
                     for each window in windows:
                         window.width(y + 1),
                         window.length(r - window.first + 1),
                         window.sealed_addresses }
    check every pitch[y] fits in one pitch, else fail and write nothing
    return Round { r, witnessed_ms, pitch }
```

- Pitches from any `Q` distinct Dropspots and any `K` distinct rounds of a
  window rebuild its `key`.

## Consumes

- The `PortalKey`, from Step 3.
- The addresses where the pitcher accepts knocks, from the platform.
- Secure entropy and a clock, from the platform.

## Produces

- An active publication, and each of its windows' `key` and `addresses`.
- Its rounds: each one's number, witnessed time, and the contents of one pitch
  for each chosen Dropspot index.
