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
addresses where the pitcher accepts knocks. The one idea: the proof is spread
across the grid, so whichever pitches survive the noise count toward it.

## Publication

```text
publish(portal_key) -> Publication
    if max_active_publications publications are active: fail CapacityExceeded
    return Publication {
        id: publication_id_bytes of secure entropy,
        next_round: 0,
        expires: now + publication_lifetime_seconds,
    }
```

- A publication is active until it expires or is retired, and emits one round
  every `round_period_ms` while it is active.
- A publication ends before 2^64 rounds.

## Window

Window `w` of a publication covers its rounds `first = w - window_rounds + 1`
through `w`. Let `Q` be `quorum_dropspot_count` and `K` be
`round_quorum_count`.

```text
open_window(w, addresses) -> Window              # when round first is emitted
    width  = polynomial mod ℓ of degree Q - 1, every coefficient random
    length = polynomial mod ℓ of degree K - 1, every coefficient random
    key = width(0) + length(0) mod ℓ
    sealed_addresses = ChaCha20-Poly1305(address_key, nonce = 12 zero bytes,
                                         aad = empty, Addresses(addresses))
    return Window { w, first, width, length, key, sealed_addresses }
```

```math
\mathtt{address\_key} = \operatorname{HMAC\text{-}SHA256}(
  \operatorname{Scalar}(\mathtt{key}),
  \operatorname{Text}(\mathtt{"portal.window.addresses"}))
```

- Each random coefficient is 64 bytes of secure entropy reduced modulo ℓ, the
  Ed25519 group order (RFC 8032).
- `addresses` are 1 to `dial_address_limit` distinct literal IP socket
  addresses where the pitcher accepts knocks, in its order of preference.
- Values of `width` at `Q` distinct points rebuild `width(0)`, and values of
  `length` at `K` distinct points rebuild `length(0)`, by Lagrange
  interpolation at 0; fewer reveal nothing about them (Shamir, "How to Share
  a Secret", CACM 1979).
- A window's `key` and the addresses it unlocks are its `knock_material`. The
  pitcher keeps each window's `key`.
- Each `address_key` seals exactly once, so its zero nonce never repeats.

## Round

```text
emit(publication, addresses) -> Round
    r = publication.next_round
    publication.next_round = r + 1
    witnessed_ms = the pitcher's clock, later than the previous round's
    open_window(r + window_rounds - 1, addresses)
    windows = the publication's windows whose first is at most r and w at least r
    indices = dropspots_written_per_round distinct Dropspot indices, uniformly at random
    for each index y in indices:
        pitch[y] = { publication.id, r, witnessed_ms,
                     for each window in windows:
                         window.w,
                         window.width(y + 1),
                         window.length(r - window.first + 1),
                         window.sealed_addresses }
    check every pitch[y] fits in one pitch, else fail and write nothing
    return Round { r, witnessed_ms, pitch }
```

- A pitch carries the `width` share for the Dropspot it is written to and the
  `length` share for its round, so pitches from any `Q` distinct Dropspots and
  any `K` distinct rounds of a window rebuild its `key`.

## Consumes

- The `PortalKey`, from Step 3.
- The addresses where the pitcher accepts knocks, from the platform.
- Secure entropy and a clock, from the platform.

## Produces

- An active publication, and the `key` of each of its windows.
- One round every `round_period_ms`: its number, its witnessed time, and the
  contents of one pitch for each chosen Dropspot index.
