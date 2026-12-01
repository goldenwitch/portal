# Portal encoding

These rules apply to every byte string the steps define.

## Canonical encoding

All cryptographic inputs are octet strings. For octet strings $a$ and $b$,
$a \parallel b$ denotes their concatenation in that order. `U8`, `U16`, `U32`,
and `U64` are fixed-width unsigned big-endian encodings. `Prefixed(bytes)`
encodes the byte length followed by the bytes:

```math
\mathrm{Prefixed}(\mathtt{bytes}) =
  \mathrm{U32}(|\mathtt{bytes}|) \parallel \mathtt{bytes}
```

`Text` is a `Prefixed` of its stated ASCII or UTF-8 encoding. Literals are
their exact ASCII bytes with no terminator. Hashes, MACs, signatures, public
keys, salts, and nonces have fixed widths, which the community's manifest
defines when the community is minted. The schemas fix field order.

Use `Text` for a label or string explicitly wrapped in `Text(...)`.

`Hex(bytes)` is `bytes` as lowercase hexadecimal text: two digits from
`0`-`9` and `a`-`f` per byte, high digit first, and nothing else.

Parsers consume the whole input, reject trailing, truncated, or oversized data
and arithmetic overflow, and enforce canonical representation before any
cryptographic or state acceptance. They accept only the schemas that the
encoding, the manifest document, and the steps define. Anything else fails
with `InvalidMessage`, except where a step names `InvalidPortalKey`. No schema
carries a version marker or reserves room for additions: the community's
manifest decides every schema. The one exception is
[extensions](extensions.md): a manifest's `[extensions]` table and the last
field of `portal.key` are optional, and hold data for layers built on Portal.
No step reads them, so no schema a step reads depends on them.

## Addresses

```math
\begin{aligned}
\mathtt{address} &= \mathrm{U8}(\mathtt{address\_family})
  \parallel \mathtt{address\_octets} \parallel \mathrm{U16}(\mathtt{port}) \\
\mathrm{Addresses}(\mathtt{addresses}) &= \mathrm{U8}(\mathtt{address\_count}) \parallel
  \underbrace{\mathtt{address} \parallel \cdots \parallel \mathtt{address}}
    _{\mathtt{address\_count}\ \text{copies}}
\end{aligned}
```

- `address_count` is at least 1 and at most the community's
  `dial_address_limit`, and the addresses are distinct.
- `address_family` is 4 or 6, with respectively 4 or 16 network-order octets.
  The port is 1..65535. IPv6 uses scope id zero, and IPv4-mapped IPv6 is
  rejected so every address has one representation.

## Scalars

A scalar is an integer modulo ℓ, the order of the field that the `window_key`
role's component shares over. `Scalar(x)` is its encoding by that field's
`encoding`, the one exception to big-endian integers. A parser accepts only
values below ℓ.
