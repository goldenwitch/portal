# Portal extensions

Extensions let a layer built on Portal carry its own data inside what a
community or a group already agrees on. A community's extensions live in its
manifest, so its community hash covers them. A group's extensions live in its
`portal.key`, and its `group_key` covers them. Every member of a group therefore
holds the same extensions of both kinds, or it cannot find the other members.

Portal itself never interprets an extension. Extensions are not settings: no
step reads them, and they change no step's schema or behavior.

## Extensions

An extension is a name and a value. A set of extensions holds:

- At least 1 and at most 256 extensions, in strictly ascending order of their
  names' bytes, so no name repeats.
- Names of 1 to 64 bytes matching `extension-name`.
- Values of at most 1048576 bytes each. A value MAY be empty.

```abnf
extension-name = lower-alnum *63( lower-alnum / "-" / "_" )
lower-alnum    = %x61-7A / DIGIT
```

An empty set is no extensions; it has no encoding of its own, and wherever
extensions may appear, an empty set appears as their absence.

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

A parser MUST accept only a set that meets every rule above.

## Community extensions

A community's extensions are the manifest's optional `[extensions]` table
([manifest](manifest.md#grammar)), each value in `Hex`.

- A minter MAY give a community extensions, and they MUST stay fixed once the
  community is minted, as every other part of the manifest does (Step 1).
- Because the community hash covers them, communities whose extensions differ
  are different communities and MUST NOT interoperate.
- A Dropspot MUST ignore them.

## Group extensions

A group's extensions are the optional last field of `portal.key`, which enter
its `group_key` ([Step 2](steps/02-mint-portal.md)).

- A minter MAY give a group extensions when it mints the group, and they MUST
  stay fixed for the group's life.
- Copies of one `group_secret` minted with different extensions derive
  unrelated group keys, so their holders cannot open each other's pitches.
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
