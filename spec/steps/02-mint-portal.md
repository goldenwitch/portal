# Step 2: Mint a group of portals

A group is minted once, from one point. The minter draws one secret, and every
portal holding a copy of the result is a member. Each member can find and
reach every other member, and verifies discovery, tunnels, and actions
locally, without reaching any authority at runtime.

## Who

Whoever mints the group, and each portal that receives a copy.

## Settings

| Setting | Used for |
| --- | --- |
| `digest_algorithm`, `group` label | The group key |

## Requirements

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

Group minting MUST draw a 32-byte `group_secret` from secure entropy and
produce one `MintedPortal` holding the verified community and `group_secret`.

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

```text
group_key = HMAC-SHA256(group_secret, Text("portal.group") || community_hash)
```

- `group_key` is the preshared trust. Discovery MUST seal and open pitches
  under it ([step 5](05-seal-pitches.md), [step 8](08-open-slots.md)), and
  `group_secret` MUST serve only to derive it.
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

```text
minted_portal = Prefixed(manifest) || community_hash || group_secret
```

- `manifest` is the canonical form, and `group_secret` is 32 bytes.
- A reader MUST reject the file unless `manifest` passes the checks under
  [Community](#community) and `community_hash` is its community hash.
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
