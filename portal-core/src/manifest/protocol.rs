// SPDX-License-Identifier: BUSL-1.1
//! The Protocol block of `spec/manifest.md`, byte for byte, and the composition it holds.

use zeroize::Zeroizing;

use crate::{
    crypto::{
        ChaCha20Poly1305, Ed25519, Hmac, KeyPair, Nonce, PUBLIC_KEY_BYTES, SIGNATURE_BYTES, Sha256,
        X25519,
    },
    encoding::label,
    entropy::Entropy,
    failure::Failure,
    shamir::{Ed25519Scalars, ScalarEncoding, Shamir},
};

pub const PROTOCOL_BLOCK: &str = r#"[protocol]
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
"#;

/// A community's composition: the component that fills each role of `[protocol.roles]`, and
/// with it, for a role that needs `MAC` or `Sign`, the label of its name in `[protocol.labels]`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Protocol {
    pub community_hash: Sha256,
    pub group_key: MacRole,
    pub pitch_key: MacRole,
    pub pitch: ChaCha20Poly1305,
    pub address_key: MacRole,
    pub addresses: ChaCha20Poly1305,
    pub window_key: Shamir,
    pub knock_key: MacRole,
    pub knock: MacRole,
    pub knock_reply: MacRole,
    pub pin: Sha256,
    pub session: SignRole,
    pub session_agreement: X25519,
    pub rejoin_key: MacRole,
}

/// A role whose operation takes a label: the component that fills it, and the label of its
/// name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Labeled<C> {
    pub component: C,
    pub label: &'static str,
}

/// A role that needs `MAC`.
pub type MacRole = Labeled<Hmac>;

/// A role that needs `Sign`.
pub type SignRole = Labeled<Ed25519>;

impl MacRole {
    /// `MAC(key, Text(label) ‖ parts…)`.
    pub fn mac(&self, key: &[u8], parts: &[&[u8]]) -> Zeroizing<[u8; 32]> {
        self.component.mac(key, self.label, parts)
    }

    /// Whether `tag` is `MAC(key, Text(label) ‖ parts…)`, compared in constant time.
    pub fn matches(&self, key: &[u8], parts: &[&[u8]], tag: &[u8]) -> bool {
        self.component.matches(key, self.label, parts, tag)
    }
}

impl SignRole {
    /// A fresh key pair of the role's component.
    pub fn key_pair(&self, entropy: &mut dyn Entropy) -> Result<KeyPair, Failure> {
        self.component.key_pair(entropy)
    }

    /// `Sign(private, Text(label) ‖ parts…)`.
    pub fn sign(&self, key: &KeyPair, parts: &[&[u8]]) -> [u8; SIGNATURE_BYTES] {
        self.component.sign(key, self.label, parts)
    }

    /// `Verify(public, Text(label) ‖ parts…, signature)`.
    pub fn verifies(
        &self,
        public: &[u8; PUBLIC_KEY_BYTES],
        parts: &[&[u8]],
        signature: &[u8; SIGNATURE_BYTES],
    ) -> bool {
        self.component
            .verifies(public, self.label, parts, signature)
    }
}

impl Protocol {
    /// The composition the Protocol block holds: each role filled by the component the block
    /// names for it, with the block's label of its name. The grammar fixes the block byte for
    /// byte, so its composition is written out here, and a test reads the block and holds the
    /// two together.
    pub const COMPOSITION: Self = {
        let hash = Sha256;
        let aead = ChaCha20Poly1305 { nonce: Nonce::Zero };
        Self {
            community_hash: hash,
            group_key: mac(label::GROUP_KEY),
            pitch_key: mac(label::PITCH_KEY),
            pitch: aead,
            address_key: mac(label::ADDRESS_KEY),
            addresses: aead,
            window_key: Shamir {
                field: Ed25519Scalars {
                    encoding: ScalarEncoding::LittleEndian32,
                },
            },
            knock_key: mac(label::KNOCK_KEY),
            knock: mac(label::KNOCK),
            knock_reply: mac(label::KNOCK_REPLY),
            pin: hash,
            session: Labeled {
                component: Ed25519,
                label: label::SESSION,
            },
            session_agreement: X25519,
            rejoin_key: mac(label::REJOIN_KEY),
        }
    };
}

/// The block's one `MAC` component, in a role with this label.
const fn mac(label: &'static str) -> MacRole {
    Labeled {
        component: Hmac { hash: Sha256 },
        label,
    }
}
