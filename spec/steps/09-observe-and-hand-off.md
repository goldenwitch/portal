# Step 9: Observe and hand off

Observing is where discovery ends for the catcher: it learns where the
pitcher accepts knocks, and gains the key that proves it took in a window.
The opened pitches of one window are counted together until they cover
enough of the window's grid to rebuild its key.

The catcher reads its opened journal from Step 8 on its own schedule. For
each window of each publication, it gathers the width shares of distinct
Dropspots and the length shares of distinct rounds. Once it has
`quorum_dropspot_count` of the first and `round_quorum_count` of the second,
it rebuilds the window's key, unseals the window's addresses, and hands off
the window. The one idea: any pitches that cover enough Dropspots and enough
rounds rebuild the key, so whichever pitches survive the noise count.

## Observing

Let `Q` be `quorum_dropspot_count` and `K` be `round_quorum_count`. Window
`w` covers rounds `first = w - window_rounds + 1` through `w`.

```text
observe(opened) -> never returns
    for each entry of opened, as it is appended:
        for each window w the entry carries, of its publication p:
            if window (p, w) was handed off: skip it
            pitches = the entries of opened that carry window (p, w)
            widths  = (y + 1, width share) for each distinct y among pitches
            lengths = (r - first + 1, length share) for each distinct r among pitches
            if |widths| >= Q and |lengths| >= K:
                key = interpolate(Q of widths) + interpolate(K of lengths) mod ℓ   # Step 4
                address_key = HMAC-SHA256(Scalar(key), Text("portal.window.addresses"))   # Step 4
                addresses = Addresses parsed from the ChaCha20-Poly1305 open of the
                            window's sealed_addresses under address_key,
                            with a zero nonce and empty aad
                unless the open or parse failed:
                    hand off Discovery { p, w, key, addresses }
```

- `interpolate` is Lagrange interpolation at 0 over the given points, modulo
  ℓ.

## Consumes

- The opened journal, from Step 8.
- The catcher's `PortalKey`, from Step 3.

## Produces

- One discovery for each window observed: its publication id, window number,
  `key`, which is its `knock_material`, and `addresses`.
