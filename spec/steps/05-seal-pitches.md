# Step 5: Seal pitches

Sealing is what makes a pitch safe to hand to a hostile Dropspot. Each pitch
is exactly one slot of bytes that look like random noise: only a member of
the group can open it, and it opens only at the Dropspot it was written to.

The pitcher seals each pitch of a round from Step 4 for the Dropspot `y` it
will be written to. A pitch holds the round's publication id, number, and
witnessed time, and one window share for each window that covers the round:
that window's width share for `y`, its length share for the round, and its
sealed addresses. The one idea: the Dropspot index is in the key, never in
the bytes, so a pitch counts only where it was written.

## Pitch

```math
\begin{aligned}
\mathtt{window\_share}_w &= \operatorname{Scalar}(\mathtt{width}_w(y + 1)) \Vert
  \operatorname{Scalar}(\mathtt{length}_w(r - \mathtt{first}_w + 1)) \Vert
  \operatorname{Prefixed}(\mathtt{sealed\_addresses}_w) \\
\mathtt{round\_data} &= \mathtt{publication\_id} \Vert \operatorname{U64}(r) \Vert
  \operatorname{I64}(\mathtt{witnessed\_ms}) \Vert
  \mathtt{window\_share}_{w_1} \Vert \cdots \Vert \mathtt{window\_share}_{w_n} \\
\mathtt{salt} &= 32\,\mathrm{bytes\ of\ secure\ entropy} \\
\mathtt{sealing\_key} &= \operatorname{HMAC\text{-}SHA256}(\mathtt{group\_key},
  \operatorname{Text}(\mathtt{"portal.pitch.key"}) \Vert
  \operatorname{U16}(y) \Vert \mathtt{salt}) \\
\mathtt{pitch} &= \mathtt{salt} \Vert
  \operatorname{ChaCha20\text{-}Poly1305}(\mathtt{sealing\_key},
    \mathtt{nonce} = 12\,\mathrm{zero\ bytes},
    \mathtt{aad} = \mathrm{empty}, \mathtt{round\_data} \Vert \mathrm{zero\ bytes})
\end{aligned}
```

- $w_1 < \cdots < w_n$ are the windows that cover round `r`:
  `max(r, window_rounds - 1)` through `r + window_rounds - 1`, so
  $n = \min(r + 1, \mathtt{window\_rounds})$.
- The zero bytes make $\lvert\mathtt{pitch}\rvert = \mathtt{slot\_size\_bytes}$.
  A round's contents fit in one pitch when
  $\lvert\mathtt{round\_data}\rvert \le \mathtt{slot\_size\_bytes} - 48$.
- The fresh `salt` gives every pitch its own `sealing_key`, so the zero nonce
  never repeats under a key. The pitches of a round share no bytes, so
  colluding Dropspots cannot link them.
- `y` enters only `sealing_key`. A pitch copied to another Dropspot fails to
  open there and adds no width share, so rebuilding a window takes
  `quorum_dropspot_count` distinct Dropspots, each holding a pitch sealed to
  its own index.
- Only a member of the group holds `group_key`, so only a member can open a
  pitch, and its tag shows that a member sealed it for `y`. A portal of
  another group or community derives a different `group_key`.
- A pitch has no magic, version, or length field. The salt is uniform and the
  ciphertext and tag are pseudorandom (ChaCha20-Poly1305, RFC 8439), so every
  byte of a pitch is indistinguishable from random to anyone without
  `group_key`.

## Consumes

- Each round's pitch contents, from Step 4.
- `group_key`, from Step 3.
- Secure entropy, from the platform.

## Produces

- One pitch for each chosen Dropspot index, exactly `slot_size_bytes` long and
  tagged with its index.
