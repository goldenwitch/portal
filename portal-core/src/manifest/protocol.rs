//! The Protocol block of `spec/manifest.md`, byte for byte, and the composition it holds.

use alloc::vec::{IntoIter, Vec};

use zeroize::Zeroizing;

use super::syntax;
use crate::{
    crypto::{
        ChaCha20Poly1305, Ed25519, Hmac, KeyPair, PUBLIC_KEY_BYTES, SIGNATURE_BYTES, Sha256, X25519,
    },
    encoding::label,
    entropy::Entropy,
    failure::Failure,
    shamir::Shamir,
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
signed_integer_encoding = "i64-twos-complement-big-endian"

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
    /// Reads the composition a manifest's canonical form holds: each component by its type,
    /// then each role by the component its slot names. `None` unless every slot resolves and
    /// every role that takes a label has the one this crate writes for it.
    pub(super) fn read(canonical: &str) -> Option<Self> {
        let mut components = Components(Vec::new());
        let (mut roles, mut labels) = (Vec::new(), Vec::new());
        // One empty line precedes each table after the first.
        for table in canonical.split("\n\n") {
            let mut lines = table.lines();
            let header = lines.next()?;
            if let Some(name) = header
                .strip_prefix("[protocol.components.")
                .and_then(|rest| rest.strip_suffix(']'))
            {
                let mut entries = lines.map(entry);
                let ("algorithm", algorithm) = entries.next()?? else {
                    return None;
                };
                components.0.push(Declared {
                    name,
                    algorithm,
                    configuration: entries.collect::<Option<_>>()?,
                });
            } else if header == "[protocol.roles]" {
                roles = lines.map(entry).collect::<Option<_>>()?;
            } else if header == "[protocol.labels]" {
                labels = lines.map(entry).collect::<Option<_>>()?;
            }
        }

        let mut slots = Slots {
            components: &components,
            roles: roles.into_iter(),
            labels: labels.into_iter(),
        };
        let protocol = Self {
            community_hash: slots.fill("community_hash")?,
            group_key: slots.fill_labeled("group_key", label::GROUP_KEY)?,
            pitch_key: slots.fill_labeled("pitch_key", label::PITCH_KEY)?,
            pitch: slots.fill("pitch")?,
            address_key: slots.fill_labeled("address_key", label::ADDRESS_KEY)?,
            addresses: slots.fill("addresses")?,
            window_key: slots.fill("window_key")?,
            knock_key: slots.fill_labeled("knock_key", label::KNOCK_KEY)?,
            knock: slots.fill_labeled("knock", label::KNOCK)?,
            knock_reply: slots.fill_labeled("knock_reply", label::KNOCK_REPLY)?,
            pin: slots.fill("pin")?,
            session: slots.fill_labeled("session", label::SESSION)?,
            session_agreement: slots.fill("session_agreement")?,
            rejoin_key: slots.fill_labeled("rejoin_key", label::REJOIN_KEY)?,
        };
        slots.is_spent().then_some(protocol)
    }
}

/// The roles and labels of a Protocol block, taken in the block's order.
struct Slots<'a, 'c> {
    components: &'c Components<'a>,
    roles: IntoIter<(&'a str, &'a str)>,
    labels: IntoIter<(&'a str, &'a str)>,
}

impl Slots<'_, '_> {
    /// The component that fills the next role, which is `role`.
    fn fill<T: Component>(&mut self, role: &str) -> Option<T> {
        let (named, component) = self.roles.next()?;
        if named != role {
            return None;
        }
        self.components.resolve(component)
    }

    /// The next role, which is `role` and takes a label, with the next label, which has its
    /// name and is `label`.
    fn fill_labeled<T: Component>(
        &mut self,
        role: &str,
        label: &'static str,
    ) -> Option<Labeled<T>> {
        let component = self.fill(role)?;
        let (named, written) = self.labels.next()?;
        (named == role && written == label).then_some(Labeled { component, label })
    }

    /// Whether every role and label was taken.
    fn is_spent(&mut self) -> bool {
        self.roles.next().is_none() && self.labels.next().is_none()
    }
}

/// `key = "value"`, as every line of a component, of the roles, and of the labels is written.
fn entry(line: &str) -> Option<(&str, &str)> {
    let (key, value) = line.split_once(" = ")?;
    Some((key, syntax::quoted(value)?))
}

/// A component type: the name `algorithm` gives it, and how it reads its own configuration.
pub(crate) trait Component: Sized {
    const ALGORITHM: &'static str;

    /// The component these configuration lines describe, with each part it has resolved among
    /// `components`.
    fn read(configuration: &[(&str, &str)], components: &Components<'_>) -> Option<Self>;
}

/// The components a Protocol block declares.
pub(crate) struct Components<'a>(Vec<Declared<'a>>);

/// One `[protocol.components.NAME]` table.
struct Declared<'a> {
    name: &'a str,
    algorithm: &'a str,
    configuration: Vec<(&'a str, &'a str)>,
}

impl Components<'_> {
    /// The component a slot names, when it is declared and is a `T`.
    pub(crate) fn resolve<T: Component>(&self, name: &str) -> Option<T> {
        let declared = self.0.iter().find(|declared| declared.name == name)?;
        if declared.algorithm != T::ALGORITHM {
            return None;
        }
        T::read(&declared.configuration, self)
    }
}
