//! The secret PortalKey credential defined by Step 2.

use alloc::{
    string::{String, ToString},
    vec::Vec,
};
use core::{fmt, str};

use hmac::{Hmac, KeyInit, Mac};
use sha2::Sha256;
use zeroize::{Zeroize, Zeroizing};

use crate::manifest::Manifest;

/// The fixed group-secret length in the community Protocol block.
pub const GROUP_SECRET_BYTES: usize = 32;

const GROUP_KEY_LABEL: &[u8] = b"portal.group";
type HmacSha256 = Hmac<Sha256>;

/// A validated community and its secret group credentials.
///
/// The group label and community hash are public. The group secret and derived
/// key are cleared when this value is dropped, though callers and libraries may
/// retain their own copies of data they were given.
pub struct PortalKey {
    manifest: Manifest,
    group_label: String,
    group_secret: [u8; GROUP_SECRET_BYTES],
    group_key: [u8; 32],
}

impl PortalKey {
    /// Constructs a key from already-verified community data and fresh secret
    /// entropy. The supplied buffer is zeroed on success or failure.
    pub fn from_secret(
        manifest: Manifest,
        group_label: String,
        group_secret: &mut [u8; GROUP_SECRET_BYTES],
    ) -> Result<Self, InvalidPortalKey> {
        if group_label.is_empty() || u32::try_from(group_label.len()).is_err() {
            group_secret.zeroize();
            return Err(InvalidPortalKey::InvalidGroupLabel);
        }

        let group_key = match derive_group_key(&manifest, &group_label, group_secret) {
            Ok(group_key) => group_key,
            Err(error) => {
                group_secret.zeroize();
                return Err(error);
            }
        };

        let stored_secret = Zeroizing::new(*group_secret);
        group_secret.zeroize();
        Ok(Self {
            manifest,
            group_label,
            group_secret: *stored_secret,
            group_key: *group_key,
        })
    }

    /// Parses a lowercase-hex `portal.key` file and validates every field.
    pub fn from_file(file: &[u8]) -> Result<Self, InvalidPortalKey> {
        let bytes = decode_hex(file)?;
        let mut offset = 0;

        let manifest_length = usize::try_from(read_u32(&bytes, &mut offset)?)
            .map_err(|_| InvalidPortalKey::Malformed)?;
        let manifest_bytes = take(&bytes, &mut offset, manifest_length)?;
        let manifest =
            Manifest::parse(manifest_bytes).map_err(|_| InvalidPortalKey::InvalidCommunity)?;

        let stored_hash = take(&bytes, &mut offset, 32)?;
        if stored_hash != manifest.community_hash() {
            return Err(InvalidPortalKey::CommunityHashMismatch);
        }

        let label_length = usize::try_from(read_u32(&bytes, &mut offset)?)
            .map_err(|_| InvalidPortalKey::Malformed)?;
        if label_length == 0 {
            return Err(InvalidPortalKey::InvalidGroupLabel);
        }
        let label_bytes = take(&bytes, &mut offset, label_length)?;
        let group_label = str::from_utf8(label_bytes)
            .map_err(|_| InvalidPortalKey::InvalidGroupLabel)?
            .to_string();

        let secret_bytes = take(&bytes, &mut offset, GROUP_SECRET_BYTES)?;
        if offset != bytes.len() {
            return Err(InvalidPortalKey::Malformed);
        }

        let mut group_secret = Zeroizing::new([0; GROUP_SECRET_BYTES]);
        group_secret.copy_from_slice(secret_bytes);
        Self::from_secret(manifest, group_label, &mut group_secret)
    }

    /// Serializes this credential as lowercase hexadecimal, clearing the
    /// returned secret-bearing buffer when it is dropped.
    pub fn to_file(&self) -> Result<Zeroizing<Vec<u8>>, InvalidPortalKey> {
        let manifest_length =
            u32::try_from(self.manifest.as_bytes().len()).map_err(|_| InvalidPortalKey::Length)?;
        let label_length =
            u32::try_from(self.group_label.len()).map_err(|_| InvalidPortalKey::Length)?;

        let mut bytes = Zeroizing::new(Vec::new());
        bytes.extend_from_slice(&manifest_length.to_be_bytes());
        bytes.extend_from_slice(self.manifest.as_bytes());
        bytes.extend_from_slice(self.manifest.community_hash());
        bytes.extend_from_slice(&label_length.to_be_bytes());
        bytes.extend_from_slice(self.group_label.as_bytes());
        bytes.extend_from_slice(&self.group_secret);

        let capacity = bytes.len().checked_mul(2).ok_or(InvalidPortalKey::Length)?;
        let mut file = Zeroizing::new(Vec::with_capacity(capacity));
        const HEX: &[u8; 16] = b"0123456789abcdef";
        for byte in bytes.iter().copied() {
            file.push(HEX[usize::from(byte >> 4)]);
            file.push(HEX[usize::from(byte & 0x0f)]);
        }
        Ok(file)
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

impl Drop for PortalKey {
    fn drop(&mut self) {
        self.group_secret.zeroize();
        self.group_key.zeroize();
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
    Length,
    KeyDerivation,
}

impl fmt::Display for InvalidPortalKey {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Encoding => "portal.key must be lowercase hexadecimal",
            Self::InvalidCommunity => "portal.key contains an invalid community manifest",
            Self::CommunityHashMismatch => "portal.key community hash does not match its manifest",
            Self::InvalidGroupLabel => "portal.key group_label must be nonempty UTF-8",
            Self::Malformed => "portal.key has an invalid or incomplete encoding",
            Self::Length => "portal.key value exceeds its encoded length limit",
            Self::KeyDerivation => "could not derive the group key",
        })
    }
}

fn derive_group_key(
    manifest: &Manifest,
    group_label: &str,
    group_secret: &[u8; GROUP_SECRET_BYTES],
) -> Result<Zeroizing<[u8; 32]>, InvalidPortalKey> {
    let label_length =
        u32::try_from(group_label.len()).map_err(|_| InvalidPortalKey::InvalidGroupLabel)?;
    let domain_length =
        u32::try_from(GROUP_KEY_LABEL.len()).map_err(|_| InvalidPortalKey::KeyDerivation)?;
    let mut hmac =
        HmacSha256::new_from_slice(group_secret).map_err(|_| InvalidPortalKey::KeyDerivation)?;
    hmac.update(&domain_length.to_be_bytes());
    hmac.update(GROUP_KEY_LABEL);
    hmac.update(manifest.community_hash());
    hmac.update(&label_length.to_be_bytes());
    hmac.update(group_label.as_bytes());

    let mut digest = hmac.finalize().into_bytes();
    let mut group_key = Zeroizing::new([0; 32]);
    group_key.copy_from_slice(&digest);
    digest.zeroize();
    Ok(group_key)
}

fn decode_hex(file: &[u8]) -> Result<Zeroizing<Vec<u8>>, InvalidPortalKey> {
    let (pairs, []) = file.as_chunks::<2>() else {
        return Err(InvalidPortalKey::Encoding);
    };
    let mut bytes = Zeroizing::new(Vec::with_capacity(pairs.len()));
    for [high, low] in pairs {
        let high = hex_digit(*high).ok_or(InvalidPortalKey::Encoding)?;
        let low = hex_digit(*low).ok_or(InvalidPortalKey::Encoding)?;
        bytes.push((high << 4) | low);
    }
    Ok(bytes)
}

fn hex_digit(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        _ => None,
    }
}

fn read_u32(bytes: &[u8], offset: &mut usize) -> Result<u32, InvalidPortalKey> {
    let encoded: [u8; 4] = take(bytes, offset, 4)?
        .try_into()
        .map_err(|_| InvalidPortalKey::Malformed)?;
    Ok(u32::from_be_bytes(encoded))
}

fn take<'a>(
    bytes: &'a [u8],
    offset: &mut usize,
    length: usize,
) -> Result<&'a [u8], InvalidPortalKey> {
    let end = offset
        .checked_add(length)
        .ok_or(InvalidPortalKey::Malformed)?;
    let field = bytes.get(*offset..end).ok_or(InvalidPortalKey::Malformed)?;
    *offset = end;
    Ok(field)
}

#[cfg(test)]
mod tests {
    use alloc::{string::String, vec};
    use core::net::{Ipv4Addr, Ipv6Addr};

    use crate::manifest::{
        Community, Dropspot, Host, Lifecycle, ManifestSettings, PROTOCOL_BLOCK, Quorum, Version,
    };

    use super::*;

    fn manifest() -> Manifest {
        Manifest::new(ManifestSettings {
            name: String::from("https://example.com/portal/test"),
            version: Version {
                major: 1,
                minor: 0,
                patch: 0,
            },
            dropspots: vec![Dropspot {
                host: Host::Ipv4(Ipv4Addr::new(192, 0, 2, 1)),
            }],
            community: Community {
                slots_per_dropspot: 2,
                slot_size_bytes: 4096,
                dropspots_written_per_round: 1,
                dropspots_read_per_poll: 1,
                journal_entries: 1,
                opened_journal_entries: 1,
                window_rounds: 1,
                round_period_ms: 1,
                round_gap_limit_ms: 2,
                dial_address_limit: 1,
                request_deadline_ms: 1,
                well_known_port: 443,
                write_path: String::from("/dropspot/write"),
                read_path: String::from("/dropspot/read"),
                quorum: Quorum {
                    numerator: 1,
                    denominator: 1,
                },
                round_quorum: Quorum {
                    numerator: 1,
                    denominator: 1,
                },
            },
            lifecycle: Lifecycle::from_ordered([1; 9]),
        })
        .unwrap()
    }

    fn example_manifest() -> Manifest {
        let ipv6 = |address: &str| Host::Ipv6(address.parse::<Ipv6Addr>().unwrap());
        Manifest::new(ManifestSettings {
            name: String::from("https://example.com/portal/example-community"),
            version: Version {
                major: 1,
                minor: 0,
                patch: 0,
            },
            dropspots: vec![
                Dropspot {
                    host: Host::Ipv4(Ipv4Addr::new(198, 51, 100, 4)),
                },
                Dropspot {
                    host: Host::Ipv4(Ipv4Addr::new(192, 0, 2, 7)),
                },
                Dropspot {
                    host: ipv6("2001:db8::1"),
                },
                Dropspot {
                    host: ipv6("2001:db8::2"),
                },
            ],
            community: Community {
                slots_per_dropspot: 16,
                slot_size_bytes: 65_536,
                dropspots_written_per_round: 3,
                dropspots_read_per_poll: 3,
                journal_entries: 64,
                opened_journal_entries: 1_024,
                window_rounds: 3,
                round_period_ms: 1_000,
                round_gap_limit_ms: 5_000,
                dial_address_limit: 8,
                request_deadline_ms: 5_000,
                well_known_port: 443,
                write_path: String::from("/dropspot/write"),
                read_path: String::from("/dropspot/read"),
                quorum: Quorum {
                    numerator: 1,
                    denominator: 4,
                },
                round_quorum: Quorum {
                    numerator: 2,
                    denominator: 3,
                },
            },
            lifecycle: Lifecycle::from_ordered([3_600, 86_400, 3_600, 30, 3_600, 30, 64, 64, 256]),
        })
        .unwrap()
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
        let file = key.to_file().unwrap();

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
        let manifest = example_manifest();
        assert_eq!(
            manifest.hash_file(),
            "34ad3d69d718f7275890ab671a5a4184b1dbd47e44680367df25bb8341bb0f90"
        );
        let key = portal_key(manifest, "group-a", 0x33);
        let expected =
            decode_hex(b"6124e22a0e4be6c3d64d0e3886b0c9daeca9e761599b0d2ce49431062497596d")
                .unwrap();

        assert_eq!(key.group_key().as_slice(), expected.as_slice());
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
        let file = key.to_file().unwrap();

        let mut invalid_hex = Zeroizing::new(file.to_vec());
        invalid_hex[0] = b'G';
        assert!(matches!(
            PortalKey::from_file(&invalid_hex),
            Err(InvalidPortalKey::Encoding)
        ));

        let odd_length = Zeroizing::new(file[..file.len() - 1].to_vec());
        assert!(matches!(
            PortalKey::from_file(&odd_length),
            Err(InvalidPortalKey::Encoding)
        ));

        let mut trailing = Zeroizing::new(file.to_vec());
        trailing.extend_from_slice(b"00");
        assert!(matches!(
            PortalKey::from_file(&trailing),
            Err(InvalidPortalKey::Malformed)
        ));

        let mut bytes = decode_hex(&file).unwrap();
        let manifest_length = u32::from_be_bytes(bytes[..4].try_into().unwrap()) as usize;
        bytes[4 + manifest_length] ^= 1;
        let tampered_hash = encode_hex_for_test(&bytes);
        assert!(matches!(
            PortalKey::from_file(&tampered_hash),
            Err(InvalidPortalKey::CommunityHashMismatch)
        ));

        let mut invalid_label = decode_hex(&file).unwrap();
        let manifest_length = u32::from_be_bytes(invalid_label[..4].try_into().unwrap()) as usize;
        let label_offset = 4 + manifest_length + 32 + 4;
        invalid_label[label_offset] = 0xff;
        let invalid_label_file = encode_hex_for_test(&invalid_label);
        assert!(matches!(
            PortalKey::from_file(&invalid_label_file),
            Err(InvalidPortalKey::InvalidGroupLabel)
        ));
    }

    #[test]
    fn debug_redacts_secret_material() {
        let key = portal_key(manifest(), "group-a", 0x5a);
        let rendered = alloc::format!("{key:?}");
        assert!(rendered.contains("[REDACTED]"));
        assert!(!rendered.contains(&"5a".repeat(GROUP_SECRET_BYTES)));
    }

    fn encode_hex_for_test(bytes: &[u8]) -> Vec<u8> {
        let mut output = Vec::with_capacity(bytes.len() * 2);
        const HEX: &[u8; 16] = b"0123456789abcdef";
        for byte in bytes {
            output.push(HEX[usize::from(byte >> 4)]);
            output.push(HEX[usize::from(byte & 0x0f)]);
        }
        output
    }
}
