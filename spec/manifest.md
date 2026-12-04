# Portal community manifest

A community manifest is one byte string in canonical form. The grammar below
admits one canonical form for each community, so a manifest that parses is
complete and carries only known settings. Every manifest is also a valid TOML
document. A minted community stores it in files whose alphabet holds no
whitespace, so storing and moving them leaves the bytes exact.

## Grammar

The grammar uses ABNF (RFC 5234) with case-sensitive strings (`%s`, RFC
7405). `DIGIT`, `DQUOTE`, and `LF` are the RFC 5234 core rules; `URI` and
`IPv6address` are from RFC 3986. The canonical form is ASCII, every line
ends in `LF`, one empty line precedes each table after the first, and the
manifest ends with the `LF` of its last line.

```abnf
manifest          = manifest-table 1*65536dropspot community-table
                    quorum-table round-quorum-table protocol lifecycle
                    session [extensions]

manifest-table    = %s"[manifest]" LF
                    %s"name = " DQUOTE URI DQUOTE LF
                    %s"version = " DQUOTE version DQUOTE LF

dropspot          = LF %s"[[dropspots]]" LF
                    %s"host = " DQUOTE host DQUOTE LF

community-table   = LF %s"[community]" LF
                    %s"slots_per_dropspot = " uint LF
                    %s"slot_size_bytes = " uint LF
                    %s"dropspots_written_per_round = " uint LF
                    %s"dropspots_read_per_poll = " uint LF
                    %s"journal_entries = " uint LF
                    %s"opened_journal_entries = " uint LF
                    %s"window_rounds = " uint LF
                    %s"round_period_ms = " uint LF
                    %s"knock_lifetime_ms = " uint LF
                    %s"dial_address_limit = " dec-octet LF
                    %s"request_deadline_ms = " uint LF
                    %s"well_known_port = " port-number LF
                    %s"write_path = " DQUOTE dropspot-path DQUOTE LF
                    %s"read_path = " DQUOTE dropspot-path DQUOTE LF

quorum-table      = LF %s"[community.quorum]" LF
                    %s"numerator = " uint LF
                    %s"denominator = " uint LF

round-quorum-table = LF %s"[community.round_quorum]" LF
                    %s"numerator = " uint LF
                    %s"denominator = " uint LF

protocol          = LF protocol-block
protocol-block    = <the Protocol block below, byte for byte>

lifecycle         = LF %s"[lifecycle]" LF
                    %s"publication_lifetime_seconds = " uint LF
                    %s"handshake_budget_seconds = " uint LF
                    %s"idle_timeout_seconds = " uint LF
                    %s"rejoin_budget_seconds = " uint LF
                    %s"max_active_publications = " uint LF

session           = LF %s"[session]" LF
                    %s"stream_limit = " uint LF
                    %s"stream_total = " uint LF
                    %s"stream_window_bytes = " uint LF
                    %s"session_window_bytes = " uint LF

extensions        = LF %s"[extensions]" LF 1*extension
extension         = extension-name %s" = " ( hex-value / secret-value ) LF
hex-value         = DQUOTE *hex-byte DQUOTE
secret-value      = %s"{ secret = " hex-value %s" }"
extension-name    = lower-alnum *( lower-alnum / "-" / "_" )
hex-byte          = 2( DIGIT / %x61-66 )

version           = uint "." uint "." uint
uint              = "0" / %x31-39 *18DIGIT
port-number       = DIGIT / %x31-39 1*3DIGIT / %x31-35 4DIGIT
                  / "6" %x30-34 3DIGIT / "65" %x30-34 2DIGIT
                  / "655" %x30-32 DIGIT / "6553" %x30-35

lower-alnum       = %x61-7A / DIGIT

host              = IPv4address / "[" IPv6address "]"
IPv4address       = dec-octet "." dec-octet "." dec-octet "." dec-octet
dec-octet         = DIGIT / %x31-39 DIGIT / "1" 2DIGIT
                  / "2" %x30-34 DIGIT / "25" %x30-35

dropspot-path     = 1*( "/" path-segment )
path-segment      = lower-alnum *( lower-alnum / "-" / "." / "_" )
```

The Protocol block is these lines, each ending in `LF`:

```toml
[protocol]
round_coordinate_encoding = "u64-big-endian"
index_encoding = "u16-big-endian"
address_count_encoding = "u8"
address_family_encoding = "u8"
address_port_encoding = "u16-big-endian"
publication_id_bytes = 32
cleartext_version_marker = false
reserves_extension_space = false
group_secret_bytes = 32
address_ipv6_scope_id = 0
address_families = [4, 6]
reject_ipv4_mapped_ipv6 = true

[protocol.encoding]
variable_length_prefix = "u32-big-endian"
fixed_integer_endianness = "big-endian"

[protocol.labels]
group_key = "portal.group"
pitch_key = "portal.pitch.key"
address_key = "portal.window.addresses"
knock_key = "portal.knock.key"
knock = "portal.knock"
knock_reply = "portal.knock.reply"
session = "portal.session"
rejoin_key = "portal.session.rejoin"

[protocol.components.sha256]
algorithm = "SHA-256"

[protocol.components.hmac]
algorithm = "HMAC"
hash = "sha256"

[protocol.components.aead]
algorithm = "ChaCha20Poly1305"
nonce = "zero"

[protocol.components.scalars]
algorithm = "Ed25519 scalar field"
encoding = "32-bytes-little-endian"

[protocol.components.shamir]
algorithm = "Shamir"
field = "scalars"

[protocol.components.signature]
algorithm = "Ed25519"

[protocol.components.agreement]
algorithm = "X25519"

[protocol.roles]
community_hash = "sha256"
group_key = "hmac"
pitch_key = "hmac"
pitch = "aead"
address_key = "hmac"
addresses = "aead"
window_key = "shamir"
knock_key = "hmac"
knock = "hmac"
knock_reply = "hmac"
pin = "sha256"
session = "signature"
session_agreement = "agreement"
rejoin_key = "hmac"

[protocol.sealing]
salt_bytes = 32

[protocol.tunnel_keys]
key = "P-256"
signature = "ECDSA-SHA256"
presentation = "RFC 7250 raw public key"

[protocol.tls]
version = "1.3"
key_exchange = ["X25519", "secp256r1"]
cipher_suites = ["TLS_AES_128_GCM_SHA256", "TLS_CHACHA20_POLY1305_SHA256"]
alpn = "h3"
mutual_authentication = true
resumption_disabled = true
zero_rtt_disabled = true

[protocol.session]
data_limit_bytes = 16384
```

## Composition

Each algorithm is a component that the steps use only through its operation,
so a better one can replace it without changing a step. The Protocol block
composes them:

- A component is a table, `[protocol.components.NAME]`. Its `algorithm` names
  its type, and every line after that is the type's own configuration.
- Each role in `[protocol.roles]` holds the name of the component that fills
  it, and so does each part a component has, such as HMAC's `hash`.
- A reader reads each component by its type, then resolves every role and
  part to a component that provides what it needs.

| Type | Configuration | Provides |
| --- | --- | --- |
| `SHA-256` (FIPS 180-4) | None | `Hash(x)` |
| `HMAC` (RFC 2104) | `hash`, a part that provides `Hash` | `MAC(key, x)` |
| `ChaCha20Poly1305` (RFC 8439) | `nonce`, where `"zero"` is the all-zero nonce | `AEAD(key, nonce, aad, x)` |
| `Ed25519 scalar field` (RFC 8032) | `encoding`, where `"32-bytes-little-endian"` is 32 bytes, least significant first | `ℓ`, its order; `Scalar(x)`; and a random scalar, which is 64 bytes of secure entropy reduced modulo `ℓ` |
| `Shamir` ("How to Share a Secret", CACM 1979) | `field`, a part that provides `ℓ`, `Scalar`, and random scalars | `Split(secret, t)`, a polynomial modulo `ℓ` of degree `t - 1` that is `secret` at 0 and whose other coefficients are random scalars; `Share(sharing, i)`, its value at `i`; and `Rebuild(shares)`, Lagrange interpolation at 0 over `t` shares |
| `Ed25519` (RFC 8032) | None | A key pair, whose private key is 32 bytes of secure entropy and whose public key is 32 bytes; `Sign(private, x)`, 64 bytes; and `Verify(public, x, signature)`, which fails when `public` or the signature's `R` has small order |
| `X25519` (RFC 7748) | None | A key pair, whose private key is 32 bytes of secure entropy and whose public key is 32 bytes; and `Agree(private, public)`, 32 bytes, which fails when they are all zero |

| Role | Needs | Used for |
| --- | --- | --- |
| `community_hash` | `Hash` | The [community hash](#community-hash) |
| `group_key` | `MAC` | `group_key` (Step 2) |
| `pitch_key` | `MAC` | `sealing_key` (Steps 5, 8) |
| `pitch` | `AEAD` | `pitch` (Steps 5, 8) |
| `address_key` | `MAC` | `address_key` (Steps 4, 9) |
| `addresses` | `AEAD` | `sealed_addresses` (Steps 4, 9) |
| `window_key` | `Split`, `Share`, `Rebuild` | A window's `width`, `length`, and `key` (Steps 4, 5, 9) |
| `knock_key` | `MAC` | `knock_key` (Step 10) |
| `knock` | `MAC` | `knock` (Step 10) |
| `knock_reply` | `MAC` | `reply` (Step 10) |
| `pin` | `Hash` | A tunnel key's pin (Steps 10, 11) |
| `session` | Key pairs, `Sign`, `Verify` | A session key and its `Hello` (Step 12) |
| `session_agreement` | Key pairs, `Agree` | An agreement key (Step 12) |
| `rejoin_key` | `MAC` | `rejoin_key` (Step 12) |

Each role that needs `MAC` or `Sign` has a label, the entry of its name in
`[protocol.labels]`. The steps write the label out where the role's `MAC` or
`Sign` takes it.

## Constraints

A manifest that matches the grammar is valid when it also satisfies:

- Every `uint` is at most 2^63 - 1.
- `IPv6address` is in its RFC 5952 canonical text form.
- `slots_per_dropspot` is at least 2, and `slot_size_bytes` is in
  4096..65536.
- `journal_entries`, `opened_journal_entries`, `window_rounds`,
  `round_period_ms`, `knock_lifetime_ms`, and `request_deadline_ms` are
  positive.
- `dial_address_limit` and `well_known_port` are positive.
- In each quorum table, `numerator` and `denominator` are positive, and
  `numerator` is at most `denominator`.
- `dropspots_written_per_round` and `dropspots_read_per_poll` are each in
  1..`dropspot_count`.
- Every `[session]` setting is positive, `stream_limit` is at most
  `stream_total`, and `stream_window_bytes` is in
  `data_limit_bytes`..`session_window_bytes`.
- The `[extensions]` entries are in strictly ascending order of their names'
  bytes ([extensions](extensions.md)).

`dropspot_count` is the number of `[[dropspots]]` tables, and each entry's
position is its index. `quorum_dropspot_count` is
`ceil(numerator x dropspot_count / denominator)` of `[community.quorum]`, and
`round_quorum_count` is `ceil(numerator x window_rounds / denominator)` of
`[community.round_quorum]`, both computed, never stored.

The `[extensions]` table holds the community's extensions, each value its
bytes in `Hex`. It appears only when the community has at least one; no step
reads it, and a manifest without it is the same community it always was.

## Community hash

Let `M` be the manifest's canonical form and `L` the ASCII bytes of
`portal.community.manifest`, with `U32` and `U64` as in the encoding:

```math
\mathtt{community\_hash} =
  \mathrm{Hash}(\mathrm{U32}(|L|) \parallel L \parallel
    \mathrm{U64}(|M|) \parallel M)
```

The hash is the community's identity and is not stored in the manifest.

## Files

A minted community is two files with one name, each in the encoding's
lowercase hexadecimal, `Hex`:

- `NAME.community` holds `Hex` of the canonical form.
- `NAME.hash` holds `Hex` of its community hash.

A reader decodes the `.community` file, applies the grammar to the bytes it
holds, and accepts a `.hash` file only when it matches.

## Test vector

Minting the example source gives a community whose hash is:

```text
c16cc5129c24987f3564f5ad9eb0192961c386a0a6a582f6f5077cf0c7cb3094
```
