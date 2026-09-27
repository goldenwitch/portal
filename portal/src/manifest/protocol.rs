//! Protocol values this implementation supports. A manifest must name exactly these.

pub(super) const STRINGS: &[(&str, &str)] = &[
    ("protocol.round_coordinate_encoding", "u64-big-endian"),
    ("protocol.index_encoding", "u16-big-endian"),
    ("protocol.bootstrap_address_count_encoding", "u8"),
    ("protocol.bootstrap_address_family_encoding", "u8"),
    ("protocol.bootstrap_port_encoding", "u16-big-endian"),
    ("protocol.encoding.variable_length_prefix", "u32-big-endian"),
    ("protocol.encoding.fixed_integer_endianness", "big-endian"),
    (
        "protocol.encoding.signed_integer_encoding",
        "i64-twos-complement-big-endian",
    ),
    (
        "protocol.encoding.binary_header_encoding",
        "lowercase-hex-32-bytes",
    ),
    (
        "protocol.labels.discovery_context",
        "portal.discovery.context",
    ),
    (
        "protocol.labels.discovery_signature",
        "portal.discovery.signature",
    ),
    ("protocol.labels.discovery_hpke", "portal.discovery.hpke"),
    ("protocol.labels.tunnel_context", "portal.tunnel.context"),
    ("protocol.labels.tunnel_proof", "portal.tunnel.proof"),
    (
        "protocol.labels.tls_exporter",
        "EXPORTER-Portal-Authorization",
    ),
    ("protocol.pitch_crypto.hpke_mode", "base"),
    (
        "protocol.pitch_crypto.hpke_kem",
        "DHKEM(X25519, HKDF-SHA256)",
    ),
    ("protocol.pitch_crypto.hpke_kem_id", "0x0020"),
    ("protocol.pitch_crypto.hpke_kdf", "HKDF-SHA256"),
    ("protocol.pitch_crypto.hpke_kdf_id", "0x0001"),
    ("protocol.pitch_crypto.hpke_aead", "ChaCha20Poly1305"),
    ("protocol.pitch_crypto.hpke_aead_id", "0x0003"),
    ("protocol.pitch_crypto.signature", "Ed25519"),
    ("protocol.certificates.version", "X.509 v3"),
    ("protocol.certificates.identity_key", "P-256"),
    ("protocol.certificates.identity_signature", "ECDSA-SHA256"),
    ("protocol.tls.version", "1.3"),
    ("protocol.tls.alpn", "h3"),
    (
        "protocol.tunnel_authorization",
        "HMAC-SHA256 keyed by the channel secret and bound to a TLS exporter",
    ),
    ("protocol.digest_algorithm", "SHA-256"),
    (
        "protocol.negotiation_close_reason",
        "tunnel negotiation failed",
    ),
    ("protocol.opening.time_path", "/portal.Portal/Time"),
    (
        "protocol.opening.confirm_path",
        "/portal.Portal/Time/Confirm",
    ),
    ("protocol.opening.header_prefix", "portal-"),
    ("protocol.actions.header_prefix", "portal-action-"),
];

pub(super) const INTEGERS: &[(&str, i64)] = &[
    ("protocol.bootstrap_nonce_bytes", 32),
    ("protocol.canonical_name_max_bytes", 253),
    ("protocol.canonical_label_max_bytes", 63),
    ("protocol.channel_text_max_bytes", 255),
    ("protocol.channel_secret_bytes", 32),
    ("protocol.clock_uncertainty_ms", 250),
    ("protocol.negotiation_close_code", 256),
    ("protocol.action_id_max_bytes", 255),
    ("protocol.certificates.tunnel_leaf_serial_random_bytes", 16),
    ("protocol.bootstrap_ipv6_scope_id", 0),
];

pub(super) const BOOLEANS: &[(&str, bool)] = &[
    ("protocol.cleartext_version_marker", false),
    ("protocol.reserves_extension_space", false),
    ("protocol.reject_ipv4_mapped_ipv6", true),
    ("protocol.proof_comparison_constant_time", true),
    ("protocol.tls.mutual_certificate_authentication", true),
    ("protocol.tls.resumption_disabled", true),
    ("protocol.tls.zero_rtt_disabled", true),
];

pub(super) const STRING_SETS: &[(&str, &[&str])] = &[
    ("protocol.tls.key_exchange", &["X25519", "secp256r1"]),
    (
        "protocol.tls.cipher_suites",
        &["TLS_AES_128_GCM_SHA256", "TLS_CHACHA20_POLY1305_SHA256"],
    ),
];

pub(super) const INTEGER_SETS: &[(&str, &[i64])] =
    &[("protocol.bootstrap_address_families", &[4, 6])];

/// Protocol choices the spec leaves pending; a manifest must name one of each.
pub(super) const UNDECIDED: &[&str] = &[
    "protocol.km.threshold_sharing_scheme",
    "protocol.km.share_encoding",
    "protocol.km.correct_opening_proof",
    "protocol.km.share_block_encoding",
];
