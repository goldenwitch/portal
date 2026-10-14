//! The Protocol block of `spec/manifest.md`, byte for byte.

pub const PROTOCOL_BLOCK: &str = r#"[protocol]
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
"#;
