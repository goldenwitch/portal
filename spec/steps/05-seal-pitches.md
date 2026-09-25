# Step 5: Seal pitches

The pitcher turns one round into N pitches, one per Dropspot, each bound to the
Dropspot it will be written to.

## Who

A pitcher.

## Settings

| Setting | Scope | Used for |
| --- | --- | --- |
| N and the Dropspot list | Community | One pitch per index |
| S, slot size | Community | Exact pitch size |
| Index encoding (`U16`) | Protocol | Binding in `X` |
| Discovery labels | Protocol | `D`, `SIG`, `info` |
| HPKE suite and Ed25519 | Protocol | Sealing and signing |

## Requirements

For one round sealed to Dropspot index `i`:

```text
D = Text("portal.discovery.context") || Text(channel_domain)
    || Text(channel_id) || pitcher_identity_digest || catcher_identity_digest
    || pitcher_ed25519_public_key || catcher_x25519_public_key
X = D || U16(i)
M = U64(round) || I64(witnessed_ms) || V(B) || V(K)
SIG = Ed25519.Sign(pitcher_discovery_signing_key,
                   Text("portal.discovery.signature") || V(X) || V(M))
P = V(M) || SIG || Z
Z = zero bytes filling the remainder of P
info = SHA256(Text("portal.discovery.hpke") || V(X))
enc, ct = HPKE.SealBase(catcher_x25519_public_key, info, empty_aad, P)
pitch = U(enc) || ct
```

Encodings follow [encoding.md](../encoding.md). Identity digests are
[portal hashes](../vocabulary.md#tunnel-identity). Raw Ed25519 and X25519
public keys are each 32 bytes, and `SIG` is 64 bytes.

- `i` enters the HPKE info and the signature input through `X`, and never
  appears in the pitch bytes. A pitch copied to another Dropspot therefore
  fails to open there.
- `round`, `witnessed_ms`, and `B` come from [step 4](04-publish.md). The
  session nonce inside `B` identifies the publication, so each pitch carries
  one point on one publication's axis. All N pitches of one round share
  `round`, `witnessed_ms`, `B`, and `K`.
- `K` is the round's knock material: the round key and the knock nonce that
  [step 10](10-knock.md) uses.
- `U(enc)` encodes the 32-byte encapsulated key so that it is indistinguishable
  from uniform random bytes. The pitch has no magic, version, or length field:
  `|pitch|` is exactly S, so `|ct| = S - |U(enc)|` and `|P| = |ct| - 16`.
- Each pitch uses a fresh single-shot HPKE context at sequence zero, so the N
  pitches of a round share no bytes. No pitch is ever resealed or
  retransmitted.
- The HPKE library performs KEM input validation, including rejection of an
  all-zero X25519 shared secret.
- The largest `B` and `M` follow from the dial-address limit, the 253-byte
  name, and the size of `K`, and remain parse limits inside the pitch.

## Hands on

N pitches, each tagged with its index, to [step 6](06-write-and-store.md).

## Source

[Dropspot core specification](../../proposals/Dropspot%20core%20specification.md):
The pitch.
[Dropspot binding proposal](../../proposals/Dropspot%20binding%20proposal.md):
Sealing.

## Pending

- The uniform encoding `U`: the outer-encoding task in
  [engineering-opens.vine](../../engineering-opens.vine).
- The encoding of `K`, which follows the knock construction.
