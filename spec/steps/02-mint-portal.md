# Step 2: Mint a portal key

One minter takes a minted community and a `group_label`, draws a fresh
`group_secret`, and writes all three into `portal.key`. Every member of the
group gets an identical copy, and holding a copy is all membership is: there
is no member list and no revocation, so removing someone means minting a new
group. From its copy, each member derives `group_key`, the group's preshared
trust. `portal-cli mint-key` mints a portal key.

## Minting

- Minting MUST take Step 1's `NAME.community` and `NAME.hash`, and MUST accept
  them only when the manifest matches the manifest grammar and constraints
  and `NAME.hash` holds its community hash.
- Minting MUST take a nonempty UTF-8 `group_label`, a name for people that is
  neither secret nor unique. Wherever the label enters a byte string, it MUST
  be its exact UTF-8 bytes, without Unicode normalization, encoded with
  `Text`.
- Minting MUST draw `group_secret` as `group_secret_bytes` bytes of secure
  entropy, and from nothing else: never a passphrase, another group, or
  material the members contribute or negotiate.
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
  changes after minting.
- A reader MUST reject `portal.key` unless it holds exactly that: a manifest
  that passes the minting checks, its community hash, a nonempty UTF-8
  `group_label`, and `group_secret_bytes` bytes of `group_secret`.
- Minting and reading MUST fail with `InvalidPortalKey`, before any network
  activity, when any check fails.
- A `PortalKey` MUST use the values of its verified manifest.
- The file is secret: whoever holds a copy is a member, and can open every
  pitch the group has sealed or will seal, including pitches recorded before
  the copy leaked. The minter MUST give it only to intended members and MUST
  NOT publish it.
- Secret-bearing `PortalKey` objects MUST redact their diagnostics and MUST
  expose `group_secret` and `group_key` only to consumers with the necessary
  scope.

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
- Every member MUST use the same `group_label`; another label derives another
  key.
- The community hash makes the same `group_secret` yield an unrelated key in
  any other community.
- `group_key` has no time input, so every member derives the same key
  whatever its clock reads.
- Knocks and tunnel proofs key from the `knock_material` that discovery
  delivers (Steps 10 and 12), so they rest on `group_key` only through
  discovery.

## Group

- A group has no member list, member identities, lifetime, or revocation. Its
  members are indistinguishable, and a copy of a member is a member.
- Removing a member, or recovering from a leaked copy, MUST be done by minting
  a new group and replacing the `portal.key` of every remaining member
  (Step 14).

## Hands on

`portal.key`, which Step 3 opens as a `Portal`, and `group_key`, which Steps 5
and 8 use.
