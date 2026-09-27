# Step 5: Seal pitches

The pitcher turns one round into N pitches, one per Dropspot, each bound to the
Dropspot it will be written to.

## Who

A pitcher.

## Settings

| Setting | Scope | Used for |
| --- | --- | --- |
| N and the Dropspot list | Community | One pitch per index |
| q | Community | `KM` sharing threshold, `ceil(q x N)` |
| S, slot size | Community | Exact pitch size |
| Frozen community hash | Community identity | Prevents cross-manifest opening |
| Index encoding (`U16`) | Protocol | Binding in `X` |
| Discovery labels | Protocol | `D`, `SIG`, `info` |
| HPKE suite and Ed25519 | Protocol | Sealing and signing |

## Requirements

For one round sealed to Dropspot index `i`:

```text
D = Text("portal.discovery.context") || community_hash || Text(channel_domain)
    || Text(channel_id) || pitcher_identity_digest || catcher_identity_digest
    || pitcher_ed25519_public_key || catcher_x25519_public_key
X = D || U16(i)
R = U64(round) || I64(witnessed_ms) || V(B) || V(KM_share_i)
SIG = Ed25519.Sign(pitcher_discovery_signing_key,
           Text("portal.discovery.signature") || V(X) || V(R))
PT = V(R) || SIG || Z
Z = zero bytes filling the remainder of PT
info = SHA256(Text("portal.discovery.hpke") || V(X))
enc, ct = HPKE.SealBase(catcher_x25519_public_key, info, empty_aad, PT)
pitch = U(enc) || ct
```

Encodings follow [encoding.md](../encoding.md). Identity digests are
[portal hashes](../vocabulary.md#tunnel-identity). Raw Ed25519 and X25519
public keys are each 32 bytes, and `SIG` is 64 bytes.
`community_hash` is the raw 32-byte value verified from the frozen manifest.
It is included in the context before the channel and peer fields.

- `i` enters the HPKE info and the signature input through `X`, and never
  appears in the pitch bytes. A pitch copied to another Dropspot therefore
  fails to open there. This binding is what makes a quorum count distinct
  Dropspots: anyone can read one Dropspot and write its bytes to another, and
  such a copy contributes no share, so presenting a recorded round at quorum
  takes `ceil(q x N)` distinct indices, each holding a pitch sealed to its own
  index.
- A profile with a different community hash derives a different discovery
  context, so its catcher cannot open or authenticate this pitch.
- `round`, `witnessed_ms`, and `B` come from [step 4](04-publish.md). The
  publication nonce inside `B` identifies the publication, so each pitch
  carries one point on one publication's axis. All N pitches of one round
  share `round`, `witnessed_ms`, and `B`; each carries its own
  `KM_share_i` for index `i`.
- `KM` is the round's knock material: the round key and knock nonce that
  [step 10](10-knock.md) uses. The pitcher splits it into N index-specific
  shares at threshold `ceil(q x N)`. Any quorum reconstructs `KM`; fewer than
  a quorum reveal no information about it. The exact sharing scheme and share
  encoding remain open.
- The signature authenticates `KM_share_i` under the index-specific context
  `X`, so a share cannot be moved to a different Dropspot index.
- `U(enc)` encodes the 32-byte encapsulated key so that it is indistinguishable
  from uniform random bytes. The pitch has no magic, version, or length field:
  `|pitch|` is exactly S, so `|ct| = S - |U(enc)|` and `|PT| = |ct| - 16`.
- Each pitch uses a fresh single-shot HPKE context at sequence zero, so the N
  pitches of a round share no bytes and colluding Dropspots cannot link them.
  No pitch is ever resealed or retransmitted.
- The HPKE library performs KEM input validation, including rejection of an
  all-zero X25519 shared secret.
- The largest `B` and `R` follow from the dial-address limit, the 253-byte
  name, and the size of `KM_share_i`, and remain parse limits inside the pitch.

## Hands on

N pitches, each tagged with its index, to [step 6](06-write-and-store.md).

## Source

[Dropspot core specification](../../proposals/Dropspot%20core%20specification.md):
The pitch.

## Pending

- The uniform encoding `U`.
- The threshold-sharing scheme for `KM` and canonical encoding of each share.
- The `KM` and `KM_share_i` encodings, coordinated with the knock construction.
- The statistical test and acceptance threshold for comparing sealed pitches
  with random slots.
