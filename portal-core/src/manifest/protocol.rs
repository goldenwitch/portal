//! The Protocol block of `spec/manifest.md`, byte for byte, and the composition it holds.

use alloc::vec::Vec;

use super::syntax;
use crate::{
    crypto::{ChaCha20Poly1305, Hmac, Sha256},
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
group = "portal.group"
pitch_key = "portal.pitch.key"
window_addresses = "portal.window.addresses"
knock_key = "portal.knock.key"
knock = "portal.knock"
knock_reply = "portal.knock.reply"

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
"#;

/// A community's composition: the component that fills each role of `[protocol.roles]`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Protocol {
    pub community_hash: Sha256,
    pub group_key: Hmac,
    pub pitch_key: Hmac,
    pub pitch: ChaCha20Poly1305,
    pub address_key: Hmac,
    pub addresses: ChaCha20Poly1305,
    pub window_key: Shamir,
    pub knock_key: Hmac,
    pub knock: Hmac,
    pub knock_reply: Hmac,
    pub pin: Sha256,
}

impl Protocol {
    /// Reads the composition a manifest's canonical form holds: each component by its type,
    /// then each role by the component its slot names. `None` unless every slot resolves.
    pub(super) fn read(canonical: &str) -> Option<Self> {
        let mut components = Components(Vec::new());
        let mut roles = Vec::new();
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
            }
        }

        let mut roles = roles.into_iter();
        // The roles in the block's order, each naming the component that fills it.
        let mut role = |name: &str| {
            let (role, component) = roles.next()?;
            (role == name).then_some(component)
        };
        let protocol = Self {
            community_hash: components.resolve(role("community_hash")?)?,
            group_key: components.resolve(role("group_key")?)?,
            pitch_key: components.resolve(role("pitch_key")?)?,
            pitch: components.resolve(role("pitch")?)?,
            address_key: components.resolve(role("address_key")?)?,
            addresses: components.resolve(role("addresses")?)?,
            window_key: components.resolve(role("window_key")?)?,
            knock_key: components.resolve(role("knock_key")?)?,
            knock: components.resolve(role("knock")?)?,
            knock_reply: components.resolve(role("knock_reply")?)?,
            pin: components.resolve(role("pin")?)?,
        };
        roles.next().is_none().then_some(protocol)
    }
}

/// `key = "value"`, as every line of a component and of the roles is written.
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
