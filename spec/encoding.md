# Portal encoding

These rules apply to every byte string the steps define.

## Canonical encoding

All cryptographic inputs are octet strings. For octet strings $a$ and $b$,
$a \Vert b$ denotes their concatenation in that order. `U8`, `U16`, `U32`,
and `U64` are fixed-width unsigned big-endian encodings, and `I64` is
fixed-width signed two's-complement big-endian. `Prefixed(bytes)` encodes the
byte length followed by the bytes:

```math
\operatorname{Prefixed}(\texttt{bytes}) =
  \operatorname{U32}(|\texttt{bytes}|) \Vert \texttt{bytes}
```

`Text` is a `Prefixed` of its stated ASCII or UTF-8 encoding. Literals are
their exact ASCII bytes with no terminator. Hashes and nonces are 32 bytes.
The schemas fix field order.

Use `Text` for a label or string explicitly wrapped in `Text(...)`. A protocol
label passed directly as a byte-string input, such as a TLS exporter label, is
its exact ASCII literal and is not length-prefixed.

`Hex(bytes)` is `bytes` as lowercase hexadecimal text: two digits from
`0`-`9` and `a`-`f` per byte, high digit first, and nothing else.

Parsers consume the whole input, reject trailing, truncated, or oversized data
and arithmetic overflow, and enforce canonical representation before any
cryptographic or state acceptance. They accept only the schemas that the
encoding, the manifest document, and the steps define. Anything else fails
with `InvalidMessage`, except where Step 2 names `InvalidPortalKey`. No schema
carries a version marker or reserves room for additions: the community's
manifest decides every schema.

An action id is a nonempty UTF-8 value of at most 255 bytes that
also satisfies HTTP header-value constraints. Binary values in HTTP headers are
exactly 64 lowercase hexadecimal characters for 32 bytes, and proofs are
compared as fixed-length bytes in constant time.

## Bootstrap

The `bootstrap` is:

```math
\begin{aligned}
\mathtt{address} &= \operatorname{U8}(\mathtt{address\_family})
  \Vert \texttt{address\_octets} \Vert \operatorname{U16}(\texttt{port}) \\
\mathtt{bootstrap} &= \operatorname{U8}(\mathtt{address\_count}) \Vert
  \underbrace{\texttt{address} \Vert \cdots \Vert \texttt{address}}
    _{\texttt{address\_count}\ \text{copies}} \Vert
  \mathtt{publication\_nonce}
\end{aligned}
```

- `address_count` is at least 1 and at most the community's dial-address limit,
  and the addresses are distinct.
- `address_family` is 4 or 6, with respectively 4 or 16 network-order octets.
  The port is 1..65535. IPv6 uses scope id zero, and IPv4-mapped IPv6 is
  rejected so every address has one representation.
- Every round of a publication carries its `bootstrap` verbatim, and
  $\mathtt{bootstrap\_digest} =
  \operatorname{SHA256}(\mathtt{bootstrap})$.

## Scalars

`knock_material` and each `knock_material_share` are scalars modulo the Ed25519
group order ℓ (RFC 8032), encoded as 32 bytes little-endian, the one
exception to big-endian integers. A parser accepts only values below ℓ.

## Run block

```math
\begin{aligned}
\mathtt{run\_block} &= \operatorname{U32}(\mathtt{record\_count}) \Vert
  \underbrace{\texttt{record} \Vert \cdots \Vert \texttt{record}}
    _{\texttt{record\_count}\ \text{records}} \\
\mathtt{record} &= \operatorname{U64}(\mathtt{round}) \Vert
  \mathtt{knock\_material}
\end{aligned}
```

`record_count` is the community's `required_contiguous_rounds`, and the
records are in round-number order.

## Tests

Portal's encodings are checked by round-trip, tamper, and rejection tests, not
by recorded byte vectors. Its cryptographic libraries are checked against
their published test vectors.
