//! The secret PortalKey credential defined by Step 2.

use alloc::{
    string::{String, ToString},
    vec::Vec,
};
use core::{fmt, str};

use zeroize::{Zeroize, Zeroizing};

use crate::{
    crypto,
    encoding::{self, Reader, label},
    manifest::Manifest,
};

/// The fixed group-secret length in the community Protocol block.
pub const GROUP_SECRET_BYTES: usize = 32;

/// A validated community and its secret group credentials.
///
/// The group label and community hash are public. The group secret and derived
/// key are cleared when this value is dropped, though callers and libraries may
/// retain their own copies of data they were given.
pub struct PortalKey {
    manifest: Manifest,
    group_label: String,
    group_secret: Zeroizing<[u8; GROUP_SECRET_BYTES]>,
    group_key: Zeroizing<[u8; 32]>,
}

impl PortalKey {
    /// Constructs a key from already-verified community data and fresh secret
    /// entropy. The supplied buffer is zeroed on success or failure.
    pub fn from_secret(
        manifest: Manifest,
        group_label: String,
        group_secret: &mut [u8; GROUP_SECRET_BYTES],
    ) -> Result<Self, InvalidPortalKey> {
        let secret = Zeroizing::new(*group_secret);
        group_secret.zeroize();
        // to_file writes both the manifest and the label as Prefixed, so both must fit one.
        encoding::length_prefix(manifest.as_bytes())
            .map_err(|_| InvalidPortalKey::InvalidCommunity)?;
        let text = group_label.as_bytes();
        let prefix = encoding::length_prefix(text)
            .ok()
            .filter(|_| !text.is_empty())
            .ok_or(InvalidPortalKey::InvalidGroupLabel)?;
        // HMAC-SHA256(group_secret, Text("portal.group") ‖ community_hash ‖ Text(group_label)).
        let hash = manifest.community_hash();
        let group_key = crypto::hmac(&*secret, label::GROUP, &[hash, &prefix, text]);
        Ok(Self {
            manifest,
            group_label,
            group_secret: secret,
            group_key,
        })
    }

    /// Parses a lowercase-hex `portal.key` file and validates every field.
    pub fn from_file(file: &[u8]) -> Result<Self, InvalidPortalKey> {
        let bytes = encoding::parse_hex(file).ok_or(InvalidPortalKey::Encoding)?;
        let malformed = |_| InvalidPortalKey::Malformed;
        let mut reader = Reader::new(&bytes);

        let manifest = Manifest::parse(reader.prefixed().map_err(malformed)?)
            .map_err(|_| InvalidPortalKey::InvalidCommunity)?;
        if reader.take(32).map_err(malformed)? != manifest.community_hash() {
            return Err(InvalidPortalKey::CommunityHashMismatch);
        }

        let label_bytes = reader.prefixed().map_err(malformed)?;
        if label_bytes.is_empty() {
            return Err(InvalidPortalKey::InvalidGroupLabel);
        }
        let group_label = str::from_utf8(label_bytes)
            .map_err(|_| InvalidPortalKey::InvalidGroupLabel)?
            .to_string();

        let mut group_secret = Zeroizing::new([0; GROUP_SECRET_BYTES]);
        group_secret.copy_from_slice(reader.take(GROUP_SECRET_BYTES).map_err(malformed)?);
        reader.finish().map_err(malformed)?;
        Self::from_secret(manifest, group_label, &mut group_secret)
    }

    /// Serializes this credential as lowercase hexadecimal, clearing the
    /// returned secret-bearing buffer when it is dropped.
    pub fn to_file(&self) -> Zeroizing<Vec<u8>> {
        let fits = "from_secret checked that both fit a Prefixed";
        let mut bytes = Zeroizing::new(Vec::new());
        encoding::prefixed(&mut bytes, self.manifest.as_bytes()).expect(fits);
        bytes.extend_from_slice(self.manifest.community_hash());
        encoding::prefixed(&mut bytes, self.group_label.as_bytes()).expect(fits);
        bytes.extend_from_slice(&*self.group_secret);
        Zeroizing::new(encoding::hex(&bytes).into_bytes())
    }

    pub fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    pub fn group_label(&self) -> &str {
        &self.group_label
    }

    /// Returns the group key to a caller already holding this secret credential.
    pub fn group_key(&self) -> &[u8; 32] {
        &self.group_key
    }
}

impl fmt::Debug for PortalKey {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("PortalKey")
            .field("manifest", &self.manifest)
            .field("group_label", &self.group_label)
            .field("group_secret", &"[REDACTED]")
            .field("group_key", &"[REDACTED]")
            .finish()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InvalidPortalKey {
    Encoding,
    InvalidCommunity,
    CommunityHashMismatch,
    InvalidGroupLabel,
    Malformed,
}

impl fmt::Display for InvalidPortalKey {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Encoding => "portal.key must be lowercase hexadecimal",
            Self::InvalidCommunity => "portal.key contains an invalid community manifest",
            Self::CommunityHashMismatch => "portal.key community hash does not match its manifest",
            Self::InvalidGroupLabel => "portal.key group_label must be nonempty UTF-8",
            Self::Malformed => "portal.key has an invalid or incomplete encoding",
        })
    }
}

#[cfg(test)]
mod tests {
    use crate::manifest::{PROTOCOL_BLOCK, tests};

    use super::*;

    fn manifest() -> Manifest {
        Manifest::new(tests::settings()).unwrap()
    }

    fn portal_key(manifest: Manifest, label: &str, secret: u8) -> PortalKey {
        let mut group_secret = [secret; GROUP_SECRET_BYTES];
        let result = PortalKey::from_secret(manifest, String::from(label), &mut group_secret);
        assert_eq!(group_secret, [0; GROUP_SECRET_BYTES]);
        result.unwrap()
    }

    #[test]
    fn portal_key_file_round_trips_and_clears_secret_input() {
        let manifest = manifest();
        let expected_hash = *manifest.community_hash();
        let key = portal_key(manifest, "group-雪", 0x5a);
        let file = key.to_file();

        assert!(
            file.iter()
                .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
        );
        let opened = PortalKey::from_file(&file).unwrap();
        assert_eq!(opened.group_label(), "group-雪");
        assert_eq!(opened.manifest().community_hash(), &expected_hash);
        assert_eq!(opened.group_key(), key.group_key());
    }

    #[test]
    fn group_key_binds_label_and_community() {
        let original_manifest = manifest();
        let mut renamed_settings = original_manifest.settings().clone();
        renamed_settings.name = String::from("https://example.com/portal/other");
        let renamed_manifest = Manifest::new(renamed_settings).unwrap();

        let original = portal_key(original_manifest.clone(), "group-a", 0x33);
        let same = portal_key(original_manifest, "group-a", 0x33);
        let different_label = portal_key(manifest(), "group-b", 0x33);
        let different_community = portal_key(renamed_manifest, "group-a", 0x33);

        assert_eq!(original.group_key(), same.group_key());
        assert_ne!(original.group_key(), different_label.group_key());
        assert_ne!(original.group_key(), different_community.group_key());
    }

    #[test]
    fn group_key_matches_known_answer() {
        let manifest = manifest();
        assert_eq!(
            manifest.hash_file(),
            "755cb3d754068bb6986d7e1066505c67acc6b107b937939465b5abe870ac507f"
        );
        let key = portal_key(manifest, "group-a", 0x33);
        assert_eq!(
            encoding::hex(key.group_key()),
            "9d24b45f12b33045f125468fe9d0fa870d807fd99e6afade697b6f8dccc454e2"
        );
    }

    #[test]
    fn group_secret_length_matches_the_community_protocol() {
        assert_eq!(GROUP_SECRET_BYTES, 32);
        assert!(
            PROTOCOL_BLOCK
                .lines()
                .any(|line| line == "group_secret_bytes = 32")
        );
    }

    #[test]
    fn empty_group_label_is_rejected_and_secret_input_is_cleared() {
        let mut group_secret = [0x24; GROUP_SECRET_BYTES];
        let result = PortalKey::from_secret(manifest(), String::new(), &mut group_secret);

        assert!(matches!(result, Err(InvalidPortalKey::InvalidGroupLabel)));
        assert_eq!(group_secret, [0; GROUP_SECRET_BYTES]);
    }

    #[test]
    fn portal_key_rejects_noncanonical_hex_tampering_and_trailing_bytes() {
        let key = portal_key(manifest(), "group-a", 0x71);
        let file = key.to_file();
        // Where the community hash and the group label start, in hex digits.
        let hash_at = 2 * (4 + key.manifest().as_bytes().len());
        let label_at = hash_at + 2 * (32 + 4);
        let tampered = |at: usize, digits: &[u8]| {
            let mut variant = file.to_vec();
            variant[at..at + digits.len()].copy_from_slice(digits);
            variant
        };
        let flipped = encoding::hex(&[key.manifest().community_hash()[0] ^ 1]);

        for (variant, expected) in [
            (tampered(0, b"G"), InvalidPortalKey::Encoding),
            (file[..file.len() - 1].to_vec(), InvalidPortalKey::Encoding),
            ([&file[..], b"00"].concat(), InvalidPortalKey::Malformed),
            (
                tampered(hash_at, flipped.as_bytes()),
                InvalidPortalKey::CommunityHashMismatch,
            ),
            (
                tampered(label_at, b"ff"),
                InvalidPortalKey::InvalidGroupLabel,
            ),
        ] {
            assert_eq!(PortalKey::from_file(&variant).err(), Some(expected));
        }
    }

    #[test]
    fn debug_redacts_secret_material() {
        let key = portal_key(manifest(), "group-a", 0x5a);
        let rendered = alloc::format!("{key:?}");
        assert!(rendered.contains("[REDACTED]"));
        assert!(!rendered.contains(&"5a".repeat(GROUP_SECRET_BYTES)));
    }
}
