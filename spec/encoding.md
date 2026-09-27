# Portal encoding

These rules apply to every byte string the steps define.

## Canonical encoding

All cryptographic inputs are octet strings. `||` is concatenation. `U8`, `U16`,
`U32`, and `U64` are fixed-width unsigned big-endian encodings, and `I64` is
fixed-width signed two's-complement big-endian. `V(bytes)` is
`U32(length) || bytes`, and `Text` is a `V` of its stated ASCII or UTF-8
encoding. Literals are their exact ASCII bytes with no terminator. Hashes and
nonces are 32 bytes. The schemas fix field order.

Use `Text` for a label or string explicitly wrapped in `Text(...)`. A protocol
label passed directly as a byte-string input, such as a TLS exporter label, is
its exact ASCII literal and is not length-prefixed.

Parsers consume the whole input, reject trailing, truncated, or oversized data
and arithmetic overflow, and enforce canonical representation before any
cryptographic or state acceptance. They accept only the schemas defined here;
anything else is `InvalidMessage`. No schema carries a version marker or
reserves room for additions: the community's manifest decides every schema.

Channel id and domain are nonempty UTF-8 strings of at most 255 bytes, compared
byte for byte. An action id is a nonempty UTF-8 value of at most 255 bytes that
also satisfies HTTP header-value constraints. Binary values in HTTP headers are
exactly 64 lowercase hexadecimal characters for 32 bytes, and proofs are
compared as fixed-length bytes in constant time.

## Bootstrap

The bootstrap `B` is:

```text
Address = U8(address_family) || address_octets || U16(port)
B = U8(address_count) || Address x address_count
    || Text(server_name) || publication_nonce
```

- `address_count` is at least 1 and at most the community's dial-address limit,
  and the addresses are distinct.
- `address_family` is 4 or 6, with respectively 4 or 16 network-order octets.
  The port is 1..65535. IPv6 uses scope id zero, and IPv4-mapped IPv6 is
  rejected so every address has one representation.
- `server_name` follows the [canonical name grammar](steps/02-mint-portal.md#canonical-names).
- Every round of a publication carries its `B` verbatim. `BH = SHA256(B)`.

## Community manifest identity

A minted manifest contains `manifest.hash_strategy` and
`manifest.community_hash`. The strategy is `sha256-portal-manifest`, and the
hash is 64 lowercase hexadecimal characters. Community minting and Portal
minting use this same algorithm.

To compute it, parse the document as TOML values, remove the top-level
`analysis` and `derived` tables and `manifest.community_hash`, and keep every
other value, including the version and strategy. TOML formatting and table key
order do not affect the hash. Sort the values of `protocol.tls.key_exchange`,
`protocol.tls.cipher_suites`, and `protocol.bootstrap_address_families` as
sets; every other array keeps its order.

Each value is encoded with a one-byte tag: `01` string, `02` signed integer,
`03` finite IEEE-754 binary64, `04` boolean, `05` TOML datetime, `06` array,
and `07` table. Byte strings and element counts are prefixed by their `U32`
length or count. Integers are `I64`; floats are their binary64 bits in
big-endian order, with negative zero normalized to positive zero; booleans are
one byte, `00` or `01`; datetimes are their canonical TOML string form. An
array is its count followed by its elements. A table is its count followed by
its entries sorted by UTF-8 key bytes, each entry being the length-prefixed key
and its encoded value. A value outside these rules is invalid.

Let `C` be the encoded root table and `L` the ASCII bytes of
`portal.community.manifest`:

```text
community_hash = SHA256(U32(|L|) || L || U64(|C|) || C)
```

The stored hash is excluded from `C`, so it verifies without recursion.
Changing any hashed value, including the semantic version, changes the
community identity; changing `analysis` or `derived` data does not. The
discovery and tunnel contexts always bind this identity, and with it the
manifest version.

## Tests

Portal's encodings are checked by round-trip, tamper, and rejection tests, not
by recorded byte vectors. The HPKE and Ed25519 libraries are checked against
RFC 9180 Appendix A.2 and RFC 8032.
