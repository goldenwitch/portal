# Step 5: Seal pitches

The pitcher turns one round into one pitch per Dropspot chosen for the round,
each bound to the Dropspot it will be written to.

## Who

A pitcher.

## Settings

| Setting | Used for |
| --- | --- |
| `dropspots_written_per_round` and the Dropspot list | One pitch per chosen index |
| `quorum_dropspot_count` | `knock_material` sharing threshold |
| `slot_size_bytes` | Exact pitch size |
| Community hash | Prevents cross-manifest opening |
| Index encoding (`U16`) | Binding in `index_context` |
| Discovery labels | `discovery_context`, `signature`, `info` |
| HPKE suite and Ed25519 | Sealing and signing |

## Requirements

For one round sealed to Dropspot `index`:

```text
discovery_context = Text("portal.discovery.context") || community_hash
    || Text(channel_domain) || Text(channel_id)
    || pitcher_identity_digest || catcher_identity_digest
    || pitcher_ed25519_public_key || catcher_x25519_public_key
index_context = discovery_context || U16(index)
round_data = U64(round) || I64(witnessed_ms) || Prefixed(bootstrap)
    || Prefixed(knock_material_share)
signature = Ed25519.Sign(pitcher_discovery_signing_key,
    Text("portal.discovery.signature") || Prefixed(index_context)
    || Prefixed(round_data))
plaintext = Prefixed(round_data) || signature || padding
padding = zero bytes filling the remainder of plaintext
info = SHA256(Text("portal.discovery.hpke") || Prefixed(index_context))
encapsulated_key, ciphertext = HPKE.SealBase(catcher_x25519_public_key, info,
    empty_aad, plaintext)
pitch = Uniform(encapsulated_key) || ciphertext
```

Encodings follow [encoding.md](../encoding.md). Identity digests are
[portal hashes](../vocabulary.md#tunnel-identity). Raw Ed25519 and X25519
public keys are each 32 bytes, and `signature` is 64 bytes.
`community_hash` is the raw 32-byte [community hash](../manifest.md#community-hash).
It is included in the context before the channel and peer fields.

- `index` enters the HPKE info and the signature input through
  `index_context`, and never appears in the pitch bytes. A pitch copied to
  another Dropspot therefore
  fails to open there. This binding is what makes a quorum count distinct
  Dropspots: anyone can read one Dropspot and write its bytes to another, and
  such a copy contributes no share, so presenting a recorded round at quorum
  takes `quorum_dropspot_count` distinct indices, each holding a pitch sealed
  to its own index.
- A portal minted in another community derives a different discovery context
  and cannot open this pitch.
- `round`, `witnessed_ms`, and `bootstrap` come from [step 4](04-publish.md).
  The publication nonce inside `bootstrap` identifies the publication, so each
  pitch carries one point on one publication's axis. All pitches of one round
  share `round`, `witnessed_ms`, and `bootstrap`; each carries its own
  `knock_material_share` for its `index`.
- `knock_material` is the round key and knock nonce that
  [step 10](10-knock.md) uses. The pitcher splits it into one index-specific
  share per chosen index at threshold `quorum_dropspot_count`. Any quorum
  reconstructs `knock_material`; fewer than a quorum reveal no information
  about it.
- The signature authenticates `knock_material_share` under `index_context`,
  so a share cannot be moved to a different Dropspot index.
- `Uniform(encapsulated_key)` encodes the 32-byte encapsulated key so that it
  is indistinguishable from uniform random bytes. The pitch has no magic,
  version, or length field: `|pitch|` is exactly `slot_size_bytes`, so
  `|ciphertext| = slot_size_bytes - |Uniform(encapsulated_key)|` and
  `|plaintext| = |ciphertext| - 16`.
- Each pitch uses a fresh single-shot HPKE context at sequence zero, so the
  pitches of a round share no bytes and colluding Dropspots cannot link them.
  No pitch is ever resealed or retransmitted.
- The HPKE library performs KEM input validation, including rejection of an
  all-zero X25519 shared secret.
- The largest `bootstrap` and `round_data` follow from the dial-address limit,
  the 253-byte name, and the size of `knock_material_share`, and remain parse
  limits inside the pitch.

## Hands on

One pitch per chosen index, each tagged with its index, to
[step 6](06-write-and-store.md).

## Pending

- The `Uniform` encoding.
- The threshold-sharing scheme for `knock_material`, and the encodings of
  `knock_material` and `knock_material_share`.
- The statistical test and acceptance threshold for comparing sealed pitches
  with random slots.
