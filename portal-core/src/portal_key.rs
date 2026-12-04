// SPDX-License-Identifier: BUSL-1.1
//! Step 2's `PortalKey`.

use alloc::{
    string::{String, ToString},
    vec::Vec,
};
use core::{fmt, str};

use zeroize::{Zeroize, Zeroizing};

use crate::{
    encoding::{self, Reader},
    extensions::Extensions,
    manifest::Manifest,
};

/// The Protocol block's `group_secret_bytes`.
pub const GROUP_SECRET_BYTES: usize = 32;

/// The group secret and key are cleared when this value is dropped, though callers and
/// libraries may retain their own copies of data they were given.
pub struct PortalKey {
    manifest: Manifest,
    group_label: String,
    group_secret: Zeroizing<[u8; GROUP_SECRET_BYTES]>,
    group_extensions: Extensions,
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
        Self::with_extensions(manifest, group_label, Extensions::none(), group_secret)
    }

    /// `from_secret` for a group with `group_extensions` (`spec/extensions.md`), which its
    /// `group_key` binds. The supplied buffer is zeroed on success or failure.
    pub fn with_extensions(
        manifest: Manifest,
        group_label: String,
        group_extensions: Extensions,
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
        // Step 2's `group_key`. A group without extensions adds nothing to it.
        let hash = manifest.community_hash();
        let extensions = group_extensions.encode();
        let group_key = manifest
            .protocol()
            .group_key
            .mac(&*secret, &[hash, &prefix, text, extensions.as_slice()]);
        Ok(Self {
            manifest,
            group_label,
            group_secret: secret,
            group_extensions,
            group_key,
        })
    }

    /// Step 3's `turn`, from the file's contents.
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
        // Whatever follows the secret is the group's extensions.
        let group_extensions =
            Extensions::parse(reader.rest()).map_err(|_| InvalidPortalKey::InvalidExtensions)?;
        Self::with_extensions(manifest, group_label, group_extensions, &mut group_secret)
    }

    /// The `portal.key` file, in a buffer cleared when it is dropped.
    pub fn to_file(&self) -> Zeroizing<Vec<u8>> {
        let fits = "from_secret checked that both fit a Prefixed";
        let mut bytes = Zeroizing::new(Vec::new());
        encoding::prefixed(&mut bytes, self.manifest.as_bytes()).expect(fits);
        bytes.extend_from_slice(self.manifest.community_hash());
        encoding::prefixed(&mut bytes, self.group_label.as_bytes()).expect(fits);
        bytes.extend_from_slice(&*self.group_secret);
        bytes.extend_from_slice(&self.group_extensions.encode());
        Zeroizing::new(encoding::hex(&bytes).into_bytes())
    }

    pub fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    pub fn group_label(&self) -> &str {
        &self.group_label
    }

    /// The group's extensions (`spec/extensions.md`), which no step reads.
    pub fn group_extensions(&self) -> &Extensions {
        &self.group_extensions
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
            // Each secret value redacts itself.
            .field("group_extensions", &self.group_extensions)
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
    InvalidExtensions,
    Malformed,
}

impl fmt::Display for InvalidPortalKey {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Encoding => "portal.key must be lowercase hexadecimal",
            Self::InvalidCommunity => "portal.key contains an invalid community manifest",
            Self::CommunityHashMismatch => "portal.key community hash does not match its manifest",
            Self::InvalidGroupLabel => "portal.key group_label must be nonempty UTF-8",
            Self::InvalidExtensions => "portal.key group extensions are invalid",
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
            "c16cc5129c24987f3564f5ad9eb0192961c386a0a6a582f6f5077cf0c7cb3094"
        );
        let key = portal_key(manifest, "group-a", 0x33);
        assert_eq!(
            encoding::hex(key.group_key()),
            "674b0407fbe41e4740a09b96e7488232067b8023f009daaf67bde62f8b361465"
        );
    }

    fn extended_key(manifest: Manifest, extensions: Extensions, secret: u8) -> PortalKey {
        let mut group_secret = [secret; GROUP_SECRET_BYTES];
        let result = PortalKey::with_extensions(
            manifest,
            String::from("group-a"),
            extensions,
            &mut group_secret,
        );
        assert_eq!(group_secret, [0; GROUP_SECRET_BYTES]);
        result.unwrap()
    }

    #[test]
    fn group_extensions_round_trip_and_enter_the_group_key() {
        let example = tests::marked(&[("example", b"hello", false), ("example-empty", b"", true)]);
        let key = extended_key(manifest(), example.clone(), 0x33);
        // `spec/extensions.md`'s test vector.
        assert_eq!(
            encoding::hex(key.group_key()),
            "22ce249f35cce97506a59d767d74f32c74b2eb25d1c61473e0f856b178df6945"
        );
        let opened = PortalKey::from_file(&key.to_file()).unwrap();
        assert_eq!(opened.group_extensions(), &example);
        assert_eq!(opened.group_key(), key.group_key());

        // No extensions is the key Step 2 always derived, in the file it always wrote.
        let plain = portal_key(manifest(), "group-a", 0x33);
        let empty = extended_key(manifest(), Extensions::none(), 0x33);
        assert_eq!(empty.group_key(), plain.group_key());
        assert_eq!(*empty.to_file(), *plain.to_file());

        // Another value, or the same values with another secret flag, is another group.
        for other in [
            tests::marked(&[("example", b"hellp", false), ("example-empty", b"", true)]),
            tests::marked(&[("example", b"hello", false), ("example-empty", b"", false)]),
        ] {
            assert_ne!(
                extended_key(manifest(), other, 0x33).group_key(),
                key.group_key()
            );
        }
    }

    #[test]
    fn group_extensions_outside_the_rules_are_refused_and_only_secret_values_redacted() {
        let extensions = tests::marked(&[("open", b"shown", false), ("shut", b"hush", true)]);
        let key = extended_key(manifest(), extensions, 0x33);
        let file = key.to_file();
        let rendered = alloc::format!("{key:?}");
        // Names always show; a value that is not secret shows too.
        assert!(rendered.contains("\"open\": \"73686f776e\""), "{rendered}");
        assert!(
            rendered.contains("\"shut\": [REDACTED; 4 bytes]"),
            "{rendered}"
        );
        assert!(!rendered.contains("68757368"), "{rendered}");

        // The encoded set after the secret, with an empty set encoded as a count of zero.
        let plain = portal_key(manifest(), "group-a", 0x33).to_file();
        let zero = [&plain[..], b"00000000"].concat();
        assert_eq!(
            PortalKey::from_file(&zero).err(),
            Some(InvalidPortalKey::InvalidExtensions)
        );
        let truncated = &file[..file.len() - 2];
        assert_eq!(
            PortalKey::from_file(truncated).err(),
            Some(InvalidPortalKey::InvalidExtensions)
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
            (
                [&file[..], b"00"].concat(),
                InvalidPortalKey::InvalidExtensions,
            ),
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
