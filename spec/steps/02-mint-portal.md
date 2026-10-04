# Step 2: Mint a group of portals

Even within a community, only portals who share a "Group" can communicate with each other. This is accomplished by "minting" a "group" of portals with shared entropy. The definition of what "group" a portal is in lives in what it can decrypt from the dropspot.

## Parameters

| Parameter | Meaning |
| --- | --- |
| `group_label` | Nonempty UTF-8 label, encoded exactly as supplied with `Text`; it is not secret or unique, and it is included in `group_key`. |
| `group_secret_bytes` | Fixed length of `group_secret`: 32 bytes, as set in the Protocol block. |
| `group_secret` | Fresh random secret shared with the group and stored in each `MintedPortal`; input key for the derivation below. |
| `group_key` | Derived preshared trust key; it is not independently chosen or stored. See the derivation below. |

### Community

- Group minting MUST take a minted community's `.community` and `.hash`
  [files](../manifest.md#files) from [step 1](01-mint-community.md) as input.
- Group minting MUST accept the manifest only if it matches the
  [grammar](../manifest.md#grammar) and satisfies the
  [constraints](../manifest.md#constraints).
- Group minting MUST compute the
  [community hash](../manifest.md#community-hash) from the manifest's
  canonical form, and MUST reject the files unless the `.hash` file holds
  exactly that hash.
- A `MintedPortal` MUST identify its community by that hash and MUST use the
  values of its verified manifest.

### Group

Group minting MUST take a nonempty UTF-8 `group_label`. Its exact UTF-8 bytes
MUST be used without Unicode normalization and encoded with `Text`.

Group minting MUST draw `group_secret_bytes` random bytes from secure entropy
for `group_secret` and produce one `MintedPortal` holding the verified
community, `group_label`, and `group_secret`.

- One minter MUST mint the whole group. `group_secret` MUST come only from
  that draw, never from a passphrase, from another group, or from material
  the members contribute or negotiate.
- The minter gives each member a copy of the same `MintedPortal`, and the
  group is exactly the portals holding one. Once it has written the
  [stored form](#stored-form), group minting MUST erase `group_secret` and
  keep no other copy.
- A group has no member list, member identities, lifetime, or revocation.
  Members are indistinguishable from each other, and a copy of a member is a
  member.
- Whoever holds a copy can open every pitch the group has sealed or will
  seal, including pitches recorded from Dropspots before the copy leaked, and
  can pitch and catch as a member.
- Removing a member, or recovering from a leaked copy, MUST be done by
  minting a new group and replacing the `MintedPortal` of every remaining
  member ([step 14](14-retire-and-close.md)).

### Group key

```math
\mathtt{group\_key} =
  \operatorname{HMAC\text{-}SHA256}(\mathtt{group\_secret},
    \operatorname{Text}(\mathtt{"portal.group"}) \Vert
    \mathtt{community\_hash} \Vert
    \operatorname{Text}(\mathtt{group\_label}))
```

- `group_key` is the preshared trust. Discovery MUST seal and open pitches
  under it ([step 5](05-seal-pitches.md), [step 8](08-open-slots.md)), and
  `group_secret` MUST serve only to derive it.
- Every member MUST use the same `group_label`; changing it changes the
  `group_key` derivation input.
- The community hash makes the same `group_secret` yield an unrelated key in
  any other community.
- Knocks and tunnel proofs key from the `knock_material` that discovery
  delivers ([step 10](10-knock.md), [step 12](12-authorize-and-agree-time.md)),
  so they rest on `group_key` only through discovery.
- `group_key` does not depend on time: every member derives the same key
  whatever its clock reads.

### Stored form

A stored `MintedPortal` is one file, `NAME.portal`, holding only lowercase
hexadecimal digits, two per byte, high digit first, of:

```math
\mathtt{minted\_portal} =
  \operatorname{Prefixed}(\mathtt{manifest}) \Vert
  \mathtt{community\_hash} \Vert
  \operatorname{Text}(\mathtt{group\_label}) \Vert
  \mathtt{group\_secret}
```

- `manifest` is the canonical form, and `group_secret` is
  `group_secret_bytes` bytes.
- `group_label` is stored as `Text(group_label)` using its exact UTF-8 bytes,
  without Unicode normalization.
- A reader MUST reject the file unless `manifest` passes the checks under
  [Community](#community), `community_hash` is its community hash, and the
  stored `group_label` is nonempty valid UTF-8.
- The file never changes after minting; a portal only reads it.
- The file is secret: whoever holds a copy is a member.

### Validation

Group minting and reading a stored form MUST fail with `InvalidMintedPortal`
before any network activity when the community fails verification or the
stored form is malformed. Secret-bearing objects MUST redact their diagnostics
and MUST expose `group_secret` and `group_key` only to consumers with the
necessary scope.

## Hands on

One `Arc<MintedPortal>`, shared unchanged by the session, discovery, and TLS
configuration in every later step. Its group key is the preshared trust:
discovery uses it directly, and direct contact proves it through the
`knock_material` that discovery delivers.
