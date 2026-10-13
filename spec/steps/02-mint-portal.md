# Step 2: Mint a portal key

A group is the portals that can talk to each other within a community. Its
`portal.key` completes the key that Step 1 began: portals that share a
community and a group can find and reach each other, and no one else can.
Every later step starts from this file, which Step 3 opens.

One minter takes a minted community and a `group_label`, draws a fresh
`group_secret`, and writes all three into `portal.key`. Every member gets an
identical copy, and holding a copy is all membership is: there is no member
list and no revocation, so removing someone means minting a new group. From
its copy, each member derives `group_key`, the group's preshared trust.
`portal-cli mint-key` mints a portal key.

## Minting

- Minting MUST take Step 1's `NAME.community` and `NAME.hash`, and MUST accept
  them only when the manifest matches the manifest grammar, satisfies its
  constraints, and has the community hash that `NAME.hash` holds.
- Minting MUST take a nonempty UTF-8 `group_label`, a human-readable name that
  need be neither secret nor unique. Wherever the label enters a byte string,
  it MUST be `Text` of its exact UTF-8 bytes, without Unicode normalization.
- Minting MUST draw `group_secret` as `group_secret_bytes` bytes of secure
  entropy, never from a passphrase, another group, or material the members
  contribute or negotiate.
- One minter MUST mint the whole group. Once `portal.key` is written, minting
  MUST erase `group_secret` and keep no other copy.

## Key file

```math
\mathtt{portal\_key} =
  \operatorname{Prefixed}(\mathtt{manifest}) \Vert
  \mathtt{community\_hash} \Vert
  \operatorname{Text}(\mathtt{group\_label}) \Vert
  \mathtt{group\_secret}
```

- `portal.key` holds $\operatorname{Hex}(\mathtt{portal\_key})$ and never
  changes after minting. Reading it yields a `PortalKey`.
- A reader MUST reject `portal.key` unless it holds exactly that, with a
  manifest that matches the manifest grammar and satisfies its constraints,
  that manifest's community hash, a nonempty UTF-8 `group_label`, and
  `group_secret_bytes` bytes of `group_secret`.
- Minting and reading MUST fail with `InvalidPortalKey`, before any network
  activity, when any check fails.
- A `PortalKey` MUST redact its diagnostics and MUST expose `group_secret` and
  `group_key` only to consumers with the necessary scope.
- The file is secret: the minter MUST give it only to intended members.

## Group key

```math
\mathtt{group\_key} =
  \operatorname{HMAC\text{-}SHA256}(\mathtt{group\_secret},
    \operatorname{Text}(\mathtt{"portal.group"}) \Vert
    \mathtt{community\_hash} \Vert
    \operatorname{Text}(\mathtt{group\_label}))
```

- Discovery MUST seal and open pitches under keys derived from `group_key`
  (Steps 5 and 8), and `group_secret` MUST serve only to derive it.
- The community hash and `group_label` make the same `group_secret` yield an
  unrelated key in any other community or under any other label.
- `group_key` has no time input, so every member derives the same key
  whatever its clock reads.
- Knocks and tunnel proofs key from the `knock_material` that discovery
  delivers (Steps 10 and 12), not from `group_key`.

## Group

- Two portals SHOULD be able to find and reach each other when they share a
  community and a group.
- A group has no member list, member identities, lifetime, or revocation:
  whoever holds a copy of `portal.key` is a member, and members are
  indistinguishable.
- Removing a member, or recovering from a leaked copy, MUST be done by minting
  a new group and replacing every remaining member's `PortalKey` (Step 14).

## Hands on

`portal.key`, which Step 3 opens as a `Portal` that owns the `PortalKey` and
its `group_key`.
