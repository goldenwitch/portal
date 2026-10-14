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
                    %s"window_rounds = " uint LF
                    %s"round_period_ms = " uint LF
                    %s"round_gap_limit_ms = " uint LF
                    %s"mean_poll_interval_ms = " uint LF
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
                    %s"leaf_lifetime_seconds = " uint LF
                    %s"max_peer_leaf_span_seconds = " uint LF
                    %s"publication_lifetime_seconds = " uint LF
                    %s"handshake_budget_seconds = " uint LF
                    %s"max_connection_seconds = " uint LF
                    %s"clock_skew_seconds = " uint LF
                    %s"max_concurrent_handshakes = " uint LF
                    %s"max_active_publications = " uint LF
                    %s"max_pending_verifications = " uint LF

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
path-segment      = %s"{index}"
                  / lower-alnum *( lower-alnum / "-" / "." / "_" )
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
clock_uncertainty_ms = 250
negotiation_close_code = 256
negotiation_close_reason = "tunnel negotiation failed"
action_id_max_bytes = 255
cleartext_version_marker = false
reserves_extension_space = false
tunnel_authorization = "HMAC-SHA256 keyed by the tunnel key and bound to a TLS exporter"
digest_algorithm = "SHA-256"
group_secret_bytes = 32
address_ipv6_scope_id = 0
address_families = [4, 6]
reject_ipv4_mapped_ipv6 = true
proof_comparison_constant_time = true

[protocol.encoding]
variable_length_prefix = "u32-big-endian"
fixed_integer_endianness = "big-endian"
signed_integer_encoding = "i64-twos-complement-big-endian"
scalar_encoding = "ed25519-scalar-32-bytes-little-endian"
binary_header_encoding = "lowercase-hex-32-bytes"

[protocol.labels]
group = "portal.group"
pitch_key = "portal.pitch.key"
window_addresses = "portal.window.addresses"
knock_round_key = "portal.knock.round_key"
knock_nonce = "portal.knock.nonce"
knock = "portal.knock"
knock_reply = "portal.knock.reply"
tunnel_key = "portal.tunnel.key"
tunnel_context = "portal.tunnel.context"
tunnel_proof = "portal.tunnel.proof"
tls_exporter = "EXPORTER-Portal-Authorization"

[protocol.sealing]
key_derivation = "HMAC-SHA256"
aead = "ChaCha20Poly1305"
salt_bytes = 32
nonce = "zero"

[protocol.knock_material]
sharing = "Shamir over the Ed25519 scalar field"
share_bytes = 32

[protocol.polling]
gaps = "exponential"

[protocol.certificates]
version = "X.509 v3"
leaf_key = "P-256"
leaf_signature = "ECDSA-SHA256"
tunnel_leaf_serial_random_bytes = 16

[protocol.tls]
version = "1.3"
key_exchange = ["X25519", "secp256r1"]
cipher_suites = ["TLS_AES_128_GCM_SHA256", "TLS_CHACHA20_POLY1305_SHA256"]
alpn = "h3"
mutual_certificate_authentication = true
resumption_disabled = true
zero_rtt_disabled = true

[protocol.opening]
time_path = "/portal.Portal/Time"
confirm_path = "/portal.Portal/Time/Confirm"
header_prefix = "portal-"

[protocol.actions]
header_prefix = "portal-action-"
```

## Constraints

A manifest that matches the grammar is valid when it also satisfies:

- Every `uint` is at most 2^63 - 1.
- `IPv6address` is in its RFC 5952 canonical text form.
- `slots_per_dropspot` is at least 2, and `slot_size_bytes` is in
  4096..65536.
- `window_rounds`, `round_period_ms`, `mean_poll_interval_ms`, and
  `request_deadline_ms` are positive, and `round_gap_limit_ms` exceeds
  `round_period_ms`.
- `dial_address_limit` and `well_known_port` are positive.
- In each quorum table, `numerator` and `denominator` are positive, and
  `numerator` is at most `denominator`.
- `dropspots_written_per_round` and `dropspots_read_per_poll` are each in
  1..`dropspot_count`.
- `write_path` and `read_path` each contain exactly one `{index}` segment, and
  they differ.

`dropspot_count` is the number of `[[dropspots]]` tables, and each entry's
position is its index. `quorum_dropspot_count` is
`ceil(numerator x dropspot_count / denominator)` of `[community.quorum]`, and
`round_quorum_count` is `ceil(numerator x window_rounds / denominator)` of
`[community.round_quorum]`, both computed, never stored.

## Community hash

Let `M` be the manifest's canonical form and `L` the ASCII bytes of
`portal.community.manifest`, with `U32` and `U64` as in the encoding:

```math
\mathtt{community\_hash} =
  \operatorname{SHA256}(\operatorname{U32}(|L|) \Vert L \Vert
    \operatorname{U64}(|M|) \Vert M)
```

The hash is the community's identity and is not stored in the manifest.

## Files

A minted community is two files with one name, each in the encoding's
lowercase hexadecimal, `Hex`:

- `NAME.community` holds `Hex` of the canonical form.
- `NAME.hash` holds `Hex` of its community hash, 64 digits.

A reader decodes the `.community` file, applies the grammar to the bytes it
holds, and accepts a `.hash` file only when it matches.

## Test vector

Minting the example source gives a community whose hash is:

```text
02e26d66141c8843515dcda8192f8a80c2221aa5d74d9e197afe163879ef1d6a
```
