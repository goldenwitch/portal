# Portal extensions

Extensions let a layer built on Portal carry its own data inside what a
community or a group already agrees on. A community's extensions live in its
manifest, so its community hash covers them. A group's extensions live in its
`portal.key`, and its `group_key` covers them. Every member of a group therefore
holds the same extensions of both kinds, or it cannot find the other members.

Portal itself never interprets an extension. Extensions are not settings: no
step reads them, and they change no step's schema or behavior.

## Extensions

An extension is a name and a value. A set of extensions holds at least 1 and
at most 256 of them.

```abnf
extension-name = lower-alnum *63( lower-alnum / "-" / "_" )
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
- A name is at most 64 bytes. A name identifies; values carry the data. Short
  names keep every diagnostic that prints them short.
- A value is at most 1048576 bytes, and a set holds at most 256 extensions.
  Every set then takes under 2^30 bytes, both encoded and as a manifest's
  `[extensions]` table in `Hex`, so a manifest that holds one still fits the
  `U32` length that `portal.key` prefixes it with (Step 2), and anything
  larger is refused rather than held.
  The value limit is large enough for a layer's documents, such as a
  protocol's definition; it is not tuned to any one layer.
- A value MAY be empty, since a layer may need only an extension's presence.
- A set holds at least one extension. The empty set is no extensions, which
  has no encoding of its own: wherever extensions may appear, an empty set
  appears as their absence. A community or group without extensions then keeps
  exactly the bytes, community hash, and `group_key` it had before extensions
  existed, and no set has two encodings.

Its byte form, with `U32`, `Text`, and `Prefixed` as in the
[encoding](encoding.md), and names in ASCII:

```math
\begin{aligned}
\mathrm{Extensions}(\mathtt{extensions}) &= \mathrm{U32}(\mathtt{count})
  \parallel \mathrm{Text}(\mathtt{name}_1) \parallel \mathrm{Prefixed}(\mathtt{value}_1)
  \parallel \cdots \parallel {} \\
  &\qquad \mathrm{Text}(\mathtt{name}_\mathtt{count}) \parallel
  \mathrm{Prefixed}(\mathtt{value}_\mathtt{count})
\end{aligned}
```

A parser MUST accept only a set that meets every rule above, so a set that
breaks one never enters a community hash or a `group_key`.

## Community extensions

A community's extensions are the manifest's optional `[extensions]` table
([manifest](manifest.md#grammar)), each value in `Hex`. `Hex` has one
spelling for any bytes, where a TOML string would need escaping rules, and it
keeps the canonical form ASCII.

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
  who disagree about them never meet, so no layer has to detect the
  disagreement at runtime.
- A group's extensions are as secret as its `portal.key`.

## Layers

A layer is whatever reads extensions, such as a protocol a group speaks over
its sessions.

- A layer SHOULD name its extensions so they cannot collide with another
  layer's, for example by starting each name with the layer's own name.
- A layer MUST NOT need anything of Portal's other than what a `PortalKey`
  and a session already expose: extensions add no hook to any step.
- A layer MAY require extensions at both scopes, and MAY constrain how a
  group's extensions relate to its community's, but it checks that itself:
  Portal checks only the rules above.

## Test vectors

The example source with this table appended to its manifest:

```toml
[extensions]
example = "68656c6c6f"
example-empty = ""
```

has the community hash:

```text
178e334558f35d25d2b310998af80a56a4d0dcdbce221c721a7831a40320154a
```

A group of the example community without that table, with `group_label`
`group-a`, a `group_secret` of 32 bytes of `0x33`, and the same two extensions
as group extensions, has the `group_key`:

```text
9e37cc8b2c02b3dc369fc1235f09937bfa4e774515b1ac8aa2040666364e4035
```
