# Portal community manifest

A community manifest is one byte string in canonical form. The grammar below
admits one canonical form for each community, so a manifest that parses is
complete and carries only known settings. Every manifest is also a valid TOML
document.

## Host artifacts

Hosts store and move text in ways that change bytes without changing content.
Before parsing, a reader removes these host artifacts, and the result is the
canonical form:

- a leading UTF-8 byte-order mark (`EF BB BF`);
- the `CR` of every `CR LF` line ending;
- a missing `LF` at the end of the last line, which the reader supplies.

The grammar applies to the canonical form, and the community hash covers it.
Every other byte, including a lone `CR`, must match the grammar.

## Grammar

The grammar uses ABNF (RFC 5234) with case-sensitive strings (`%s`, RFC
7405). `ALPHA`, `DIGIT`, `DQUOTE`, `HEXDIG`, and `LF` are the RFC 5234 core
rules; `IPv6address` is from RFC 3986. The canonical form is ASCII, every line
ends in `LF`, one empty line precedes each table after the first, and the
manifest ends with the `LF` of its last line.

```abnf
manifest          = manifest-table 1*65536dropspot community-table
                    quorum-table protocol local-bounds

manifest-table    = %s"[manifest]" LF
                    %s"version = " DQUOTE version DQUOTE LF

dropspot          = LF %s"[[dropspots]]" LF
                    %s"name = " DQUOTE identifier DQUOTE LF
                    %s"storage_id = " DQUOTE identifier DQUOTE LF
                    %s"host = " DQUOTE host DQUOTE LF
                    [ %s"fault_domain = " DQUOTE identifier DQUOTE LF ]

community-table   = LF %s"[community]" LF
                    %s"slots_per_dropspot = " uint LF
                    %s"slot_size_bytes = " uint LF
                    %s"required_contiguous_rounds = " uint LF
                    %s"round_period_ms = " uint LF
                    %s"round_gap_limit_ms = " uint LF
                    %s"mean_poll_interval_ms = " uint LF
                    %s"dial_address_limit = " dec-octet LF
                    %s"request_deadline_ms = " uint LF
                    %s"well_known_port = " port-number LF
                    %s"ip_literal_sni = " DQUOTE dns-name DQUOTE LF
                    %s"write_path = " DQUOTE dropspot-path DQUOTE LF
                    %s"read_path = " DQUOTE dropspot-path DQUOTE LF

quorum-table      = LF %s"[community.quorum]" LF
                    %s"numerator = " uint LF
                    %s"denominator = " uint LF

protocol          = LF protocol-block
protocol-block    = <the Protocol block below, byte for byte>

local-bounds      = LF %s"[local_bounds.leaf_lifetime_seconds]" LF bound
                    LF %s"[local_bounds.max_peer_leaf_span_seconds]" LF bound
                    LF %s"[local_bounds.publication_lifetime_seconds]" LF bound
                    LF %s"[local_bounds.handshake_budget_seconds]" LF bound
                    LF %s"[local_bounds.max_connection_seconds]" LF bound
                    LF %s"[local_bounds.clock_skew_seconds]" LF bound
                    LF %s"[local_bounds.max_concurrent_handshakes]" LF bound
                    LF %s"[local_bounds.max_active_publications]" LF bound
                    LF %s"[local_bounds.max_pending_verifications]" LF bound
bound             = %s"minimum = " uint LF
                    %s"maximum = " uint LF
                    %s"observable = " boolean LF

version           = uint "." uint "." uint
uint              = "0" / %x31-39 *18DIGIT
port-number       = DIGIT / %x31-39 1*3DIGIT / %x31-35 4DIGIT
                  / "6" %x30-34 3DIGIT / "65" %x30-34 2DIGIT
                  / "655" %x30-32 DIGIT / "6553" %x30-35
boolean           = %s"true" / %s"false"

identifier        = lower-alnum [ *61( lower-alnum / "-" ) lower-alnum ]
lower-alnum       = %x61-7A / DIGIT

host              = dns-name / IPv4address / "[" IPv6address "]"
dns-name          = *( identifier "." ) identifier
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
bootstrap_address_count_encoding = "u8"
bootstrap_address_family_encoding = "u8"
bootstrap_port_encoding = "u16-big-endian"
bootstrap_nonce_bytes = 32
canonical_name_max_bytes = 253
canonical_label_max_bytes = 63
channel_text_max_bytes = 255
channel_secret_bytes = 32
clock_uncertainty_ms = 250
negotiation_close_code = 256
negotiation_close_reason = "tunnel negotiation failed"
action_id_max_bytes = 255
cleartext_version_marker = false
reserves_extension_space = false
tunnel_authorization = "HMAC-SHA256 keyed by the channel secret and bound to a TLS exporter"
digest_algorithm = "SHA-256"
bootstrap_ipv6_scope_id = 0
bootstrap_address_families = [4, 6]
reject_ipv4_mapped_ipv6 = true
proof_comparison_constant_time = true

[protocol.encoding]
variable_length_prefix = "u32-big-endian"
fixed_integer_endianness = "big-endian"
signed_integer_encoding = "i64-twos-complement-big-endian"
binary_header_encoding = "lowercase-hex-32-bytes"

[protocol.labels]
discovery_context = "portal.discovery.context"
discovery_signature = "portal.discovery.signature"
discovery_hpke = "portal.discovery.hpke"
tunnel_context = "portal.tunnel.context"
tunnel_proof = "portal.tunnel.proof"
tls_exporter = "EXPORTER-Portal-Authorization"

[protocol.pitch_crypto]
hpke_mode = "base"
hpke_kem = "DHKEM(X25519, HKDF-SHA256)"
hpke_kem_id = "0x0020"
hpke_kdf = "HKDF-SHA256"
hpke_kdf_id = "0x0001"
hpke_aead = "ChaCha20Poly1305"
hpke_aead_id = "0x0003"
signature = "Ed25519"

[protocol.certificates]
version = "X.509 v3"
identity_key = "P-256"
identity_signature = "ECDSA-SHA256"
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

Settings whose values are pending, the poll-schedule noise and the `KM`
choices, enter the grammar when they are decided.

## Constraints

A manifest that matches the grammar is valid when it also satisfies:

- Every `uint` is at most 2^63 - 1.
- `dns-name` is at most 253 bytes, and its final label contains a letter.
- `IPv6address` is in its RFC 5952 canonical text form.
- Dropspot names are distinct, and storage ids are distinct.
- `slots_per_dropspot` is at least 2, and `slot_size_bytes` is in
  4096..65536.
- `required_contiguous_rounds`, `round_period_ms`, `mean_poll_interval_ms`,
  and `request_deadline_ms` are positive, and `round_gap_limit_ms` exceeds
  `round_period_ms`.
- `dial_address_limit` and `well_known_port` are positive.
- `numerator` and `denominator` are positive, and `numerator` is at most
  `denominator`.
- `write_path` and `read_path` each contain exactly one `{index}` segment, and
  they differ.
- For each Local bound, `minimum` is at most `maximum`, and `minimum` is
  positive except for `clock_skew_seconds`.

The Dropspot count N is the number of `[[dropspots]]` tables, and each entry's
position is its index. The quorum count `ceil(numerator x N / denominator)` is
computed, never stored.

## Community hash

Let `M` be the manifest's canonical form and `L` the ASCII bytes of
`portal.community.manifest`, with `U32` and `U64` as in
[encoding.md](encoding.md):

```text
community_hash = SHA256(U32(|L|) || L || U64(|M|) || M)
```

The hash is the community's identity and is not stored in the manifest. Any
change to `M`, including only the version, makes a new community. The
discovery and tunnel contexts bind this hash.

## Test vector

[vectors/manifest.toml](vectors/manifest.toml) is a manifest in canonical
form. Its community hash is:

```text
863a4e7686394f2eeea6c8c93c9947f078cfa85db839ead112380ffc3ef63b0b
```
