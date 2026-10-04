# Step 5: Seal pitches

The pitcher turns one round into one pitch per Dropspot chosen for the round,
each bound to the Dropspot it will be written to.

## Who

A pitcher.

## Settings

| Setting | Used for |
| --- | --- |
| `dropspots_written_per_round` and the Dropspot list | One pitch per chosen index |
| `slot_size_bytes` | Exact pitch size |
| Group key ([step 2](02-mint-portal.md#group-key)) | Sealing |
| `[protocol.sealing]`, `pitch_key` label | Sealing construction |
| Index encoding (`U16`) | Index binding |

## Requirements

For one round sealed to Dropspot `index`:

```math
\begin{aligned}
\mathtt{round\_data} &= \operatorname{U64}(\mathtt{round}) \Vert
  \operatorname{I64}(\mathtt{witnessed\_ms}) \Vert
  \operatorname{Prefixed}(\mathtt{bootstrap}) \\
&\quad\Vert \mathtt{knock\_material\_share} \\
\mathtt{salt} &= 32\,\mathrm{bytes\ of\ secure\ entropy} \\
\mathtt{sealing\_key} &= \operatorname{HMAC\text{-}SHA256}(\mathtt{group\_key},
  \operatorname{Text}(\mathtt{"portal.pitch.key"}) \Vert
  \operatorname{U16}(\mathtt{index}) \Vert \mathtt{salt}) \\
\mathtt{plaintext} &= \operatorname{Prefixed}(\mathtt{round\_data}) \Vert
  \mathrm{zero\ bytes} \\
\mathtt{pitch} &= \mathtt{salt} \Vert
  \operatorname{ChaCha20\text{-}Poly1305}(\mathtt{sealing\_key},
    \mathtt{nonce} = 12\,\mathrm{zero\ bytes},
    \mathtt{aad} = \mathrm{empty}, \mathtt{plaintext})
\end{aligned}
```

Encodings follow [encoding.md](../encoding.md). `knock_material_share` is the
32-byte scalar [step 4](04-publish.md) computes for `index`. ChaCha20-Poly1305
is RFC 8439, and the zero bytes make
$\lvert\mathtt{pitch}\rvert = \mathtt{slot\_size\_bytes}$:
$\lvert\mathtt{plaintext}\rvert = \mathtt{slot\_size\_bytes} - 48$.

- The fresh `salt` gives every pitch its own `sealing_key`, so the zero nonce
  never repeats under a key. The pitches of a round share no bytes, and
  colluding Dropspots cannot link them. No pitch is ever resealed or
  retransmitted.
- Only a member of the group holds `group_key`, so only a member can open
  the pitch, and the authentication tag shows that a member sealed it for that
  index.
- `index` never appears in the pitch bytes. A pitch copied to another Dropspot
  therefore fails to open there. This binding is what makes a quorum count
  distinct Dropspots: anyone can read one Dropspot and write its bytes to
  another, and such a copy contributes no share, so presenting a recorded
  round at quorum takes `quorum_dropspot_count` distinct indices, each holding
  a pitch sealed to its own index.
- A portal of another group or community derives a different group key and
  cannot open this pitch.
- `round`, `witnessed_ms`, and `bootstrap` come from [step 4](04-publish.md).
  The publication nonce inside `bootstrap` identifies the publication, so each
  pitch carries one point on one publication's axis. All pitches of one round
  share `round`, `witnessed_ms`, and `bootstrap`; each carries its own
  `knock_material_share` for its `index`.
- The pitch has no magic, version, or length field. The salt is uniform and
  the ciphertext and tag are pseudorandom, so every byte of a pitch is
  indistinguishable from random to anyone without the group key.
- The largest `bootstrap` and `round_data` follow from `dial_address_limit`,
  and remain parse limits inside the pitch.

**Randomness check**

A test seals 1,000 pitches and draws 1,000 random slots of the same size. It
applies a byte-frequency chi-squared test and a monobit test to each set at
significance 0.001, and fails if either test rejects the sealed pitches.

## Hands on

One pitch per chosen index, each tagged with its index, to
[step 6](06-write-and-store.md).
