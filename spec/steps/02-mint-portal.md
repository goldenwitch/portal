# Step 2: Mint a portal key

Given a verified community, this step mints a shared `PortalKey` for a group
and writes it to the secret file `portal.key`.

## Parameters

| Parameter | Meaning |
| --- | --- |
| `group_label` | Human-readable, non-secret, non-unique label included in the key derivation. |
| `group_secret_bytes` | Length of `group_secret`, determined by the community Protocol block. |
| `group_secret` | Fresh random secret shared with all group members. |
| `group_key` | Derived preshared trust key. |

### Community

- PortalKey minting MUST take a minted community's `.community` and `.hash`
  [files](../manifest.md#files) from [step 1](01-mint-community.md) as input.
- PortalKey minting MUST accept the manifest only if it matches the
  [grammar](../manifest.md#grammar) and satisfies the
  [constraints](../manifest.md#constraints).
- PortalKey minting MUST compute the
  [community hash](../manifest.md#community-hash) from the manifest's
  canonical form, and MUST reject the files unless the `.hash` file holds
  exactly that hash.
- A `PortalKey` MUST identify its community by that hash and MUST use the
  values of its verified manifest.

### Group

PortalKey minting MUST take a nonempty UTF-8 `group_label`. Its exact UTF-8 bytes
MUST be used without Unicode normalization and encoded with `Text`.

PortalKey minting MUST draw `group_secret_bytes` random bytes from secure entropy
for `group_secret` and produce one `PortalKey` holding the verified
community, `group_label`, and `group_secret`.
- One minter MUST mint the whole group. `group_secret` MUST come only from
  that draw, never from a passphrase, from another group, or from material
  the members contribute or negotiate.
- The minter gives each member a copy of the same `PortalKey`, and the
  group is exactly the portals holding one. Once it has written the
  [portal.key file](#stored-form), PortalKey minting MUST erase `group_secret` and
  keep no other copy.
- A group has no member list, member identities, lifetime, or revocation.
  Members are indistinguishable from each other, and a copy of a member is a
  member.
- Whoever holds a copy can open every pitch the group has sealed or will
  seal, including pitches recorded from Dropspots before the copy leaked, and
  can pitch and catch as a member.
- Removing a member, or recovering from a leaked copy, MUST be done by
  minting a new group and replacing the `PortalKey` of every remaining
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
- `group_key` does not depend on time: every member derives the same key,
  whatever its clock reads.

### Stored form

A `PortalKey` is stored in one secret file named `portal.key`, containing only
lowercase hexadecimal digits, two per byte, high digit first, of:

```math
\mathtt{portal\_key} =
  \operatorname{Prefixed}(\mathtt{manifest}) \Vert
  \mathtt{community\_hash} \Vert
  \operatorname{Text}(\mathtt{group\_label}) \Vert
  \mathtt{group\_secret}
```

- `manifest` is the canonical form, and `group_secret` is exactly
  `group_secret_bytes` bytes.
- `group_label` is stored as `Text(group_label)` using its exact UTF-8 bytes,
  without Unicode normalization.
- A reader MUST reject the file unless `manifest` passes the checks under
  [Community](#community), `community_hash` matches, the label is nonempty
  valid UTF-8, and the secret has the community-defined length.
- The file never changes after minting; a `Portal` only reads it.
- The file is secret: whoever holds a copy is a member. The minter MUST
  distribute it only to intended members and MUST NOT publish it.

### Validation

PortalKey minting and reading `portal.key` MUST fail with `InvalidPortalKey` before
any network activity when the community fails verification or the file is
malformed. Secret-bearing `PortalKey` objects MUST redact their diagnostics
and MUST expose `group_secret` and `group_key` only to consumers with the
necessary scope.

## Hands on

The `portal.key` file, opened as a runtime `Portal` in
[step 3](03-open-session.md). The `Portal` owns the `PortalKey`; discovery uses
its `group_key` as preshared trust, and direct contact proves it through the
`knock_material` that discovery delivers.
