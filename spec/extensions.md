# Portal extensions

Extensions let an [extension layer](vocabulary.md#objects), anything built on
Portal that reads them, carry its own data inside what a community or a group
already agrees on. A community's extensions live in its manifest, so its
community hash covers them. A group's extensions live in its `portal.key`, and
its `group_key` covers them. Every member of a group therefore holds the same
extensions of both kinds, or it cannot find the other members.

Portal itself never interprets an extension. Extensions are not settings: no
step reads them, and they change no step's schema or behavior.

## Extensions

An extension is a name, a value, and whether the value is secret. A set of
extensions holds at least one.

```abnf
extension-name = lower-alnum *( lower-alnum / "-" / "_" )
lower-alnum    = %x61-7A / DIGIT
```

Each rule below has one reason, given with it:

- A set's extensions are in strictly ascending order of their names' bytes.
  Every set then has one encoding, so two members holding the same extensions
  hold the same bytes, and so the same community hash or `group_key`. Strict
  order also means no name repeats, so a name stands for one value.
- A name matches `extension-name`. It is a bare TOML key, so it needs no
  quoting or escaping in the manifest, whose canonical form allows one
  spelling of each line. It is ASCII, so ordering by bytes needs no Unicode
  normalization. It has no `.`, which TOML reads as a nested table, and no
  uppercase, so no two names differ only in case. Its first byte is a letter
  or digit, so a name that a tool prints or takes as an argument never reads
  as an option.
- Each name and value, and the number of extensions, fit the `U32` that the
  byte form below gives each of them. That is the only limit on their sizes:
  it is the one the encoding needs, and what else an extension layer carries
  is its own business. A manifest that holds extensions must still fit the
  `U32` that `portal.key` prefixes it with (Step 2), as every manifest must.
- A value MAY be empty, since an extension layer may need only an
  extension's presence.
- A set holds at least one extension. The empty set is no extensions, which
  has no encoding of its own: wherever extensions may appear, an empty set
  appears as their absence. A community or group without extensions then keeps
  exactly the bytes, community hash, and `group_key` it had before extensions
  existed, and no set has two encodings.

A group's extensions take this byte form in `portal.key` and `group_key`; a
community's take the manifest's text form, below. With `U8`, `U32`, `Text`,
and `Prefixed` as in the [encoding](encoding.md), names in ASCII, and
$`\mathtt{secret}_i`$ 1 for a secret value and 0 for any other:

```math
\begin{aligned}
\mathrm{Extensions}(\mathtt{extensions}) &= \mathrm{U32}(\mathtt{count})
  \parallel \mathtt{entry}_1 \parallel \cdots \parallel
  \mathtt{entry}_\mathtt{count} \\
\mathtt{entry}_i &= \mathrm{Text}(\mathtt{name}_i) \parallel
  \mathrm{U8}(\mathtt{secret}_i) \parallel \mathrm{Prefixed}(\mathtt{value}_i)
\end{aligned}
```

The secret flag is 0 or 1 and nothing else, so each set keeps one encoding.

A parser MUST accept only a set that meets every rule above, so a set that
breaks one never enters a community hash or a `group_key`.

## Community extensions

A community's extensions are the manifest's optional `[extensions]` table
([manifest](manifest.md#grammar)), each value in `Hex`, and a secret one
written `{ secret = "HEX" }`. `Hex` has one spelling for any bytes, where a
TOML string would need escaping rules, and it keeps the canonical form ASCII.
A value that is not secret keeps the shorter spelling, since it is the
default.

- A minter MAY give a community extensions, and they MUST stay fixed once the
  community is minted, as every other part of the manifest does (Step 1).
- Because the community hash covers them, communities whose extensions differ
  are different communities and MUST NOT interoperate.
- A Dropspot MUST ignore them.

## Group extensions

A group's extensions are the optional last field of `portal.key`, which enter
its `group_key` ([Step 2](steps/02-mint-portal.md)). They come last in both, so
a key file or `group_key` input without them is exactly what it was before
extensions existed. Last, they need no length prefix: their count says where
they end, and every field before them is fixed-width or prefixed, so neither
encoding is ambiguous.

- A minter MAY give a group extensions when it mints the group, and they MUST
  stay fixed for the group's life.
- Copies of one `group_secret` minted with different extensions derive
  unrelated group keys, so their holders cannot open each other's pitches.
  This is why they enter `group_key` rather than only the key file: members
  who disagree about them never meet, so no extension layer has to detect the
  disagreement at runtime.

## Secret values

The same rules hold for a community's extensions and a group's, so there is
one notion of a secret value.

An extension is not secret unless its minter marks it secret. Most of what an
extension layer carries, such as the definition of a protocol, is no secret
once it is shared, and a value that is not secret can be shown when an
extension layer or a member needs to see what a community or key holds.

Marking a value secret keeps it out of diagnostics. It does not hide the value
from anyone who holds the file it is in: a community's extensions reach every
Dropspot that serves the community and every group in it, and a group's reach
every member. A value that must stay within a group belongs in the group's
extensions, not its community's.

- A diagnostic MUST NOT show a secret value, as a `PortalKey`'s diagnostics
  never show `group_secret` (Step 2). It MAY show its length. This holds for a
  manifest's diagnostics as much as a `PortalKey`'s.
- A diagnostic MAY show any other value.
- A diagnostic MAY show every name, secret or not. A name identifies an
  extension layer's data rather than carrying it, and a member reading what a
  community or key holds needs the names.
- An implementation SHOULD clear a secret value from memory when it is done
  with it, as it does `group_secret`.
- The secret flag is part of what the community hash or `group_key` covers,
  so the members of a community or group agree on which values are secret.

## Extension layers

An extension layer is anything built on Portal that reads extensions, such as
a protocol a group speaks over its sessions.

- An extension layer SHOULD name its extensions so they cannot collide with
  another's, for example by starting each name with its own name.
- An extension layer MUST NOT need anything of Portal's other than what a
  `PortalKey` and a session already expose: extensions add no hook to any
  step.
- An extension layer MAY require extensions at both scopes, and MAY constrain
  how a group's extensions relate to its community's, but it checks that
  itself: Portal checks only the rules above.

## Test vectors

The example source with this table appended to its manifest:

```toml
[extensions]
example = "68656c6c6f"
example-empty = { secret = "" }
```

has the community hash:

```text
df0d1faceae834da858cc16d344dae2c6b07822de8ce362dd9c67b113f25af0d
```

A group of the example community without that table, with `group_label`
`group-a`, a `group_secret` of 32 bytes of `0x33`, and the same two extensions
as group extensions, `example-empty` marked secret, has the `group_key`:

```text
e9d86fe441491f647ba6ec20f4598f94e865067e7a1a1856660742b856472550
```
