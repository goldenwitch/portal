// SPDX-License-Identifier: BUSL-1.1
//! The extensions of `spec/extensions.md`: data that layers built on Portal carry in a
//! community's manifest or a group's `portal.key`, and that no step reads.

use alloc::{collections::BTreeMap, string::String, vec::Vec};
use core::fmt;

use zeroize::Zeroizing;

use crate::encoding::{self, Reader};

/// One extension's value, and whether it is secret. Only a group's extensions can be.
#[derive(Clone, PartialEq, Eq)]
pub struct Extension {
    /// Cleared when dropped, so a secret value leaves no copy behind.
    value: Zeroizing<Vec<u8>>,
    secret: bool,
}

impl Extension {
    /// A value that is not secret.
    pub fn new(value: Vec<u8>) -> Self {
        Self {
            value: Zeroizing::new(value),
            secret: false,
        }
    }

    /// A secret value: no diagnostic shows it.
    pub fn secret(value: Vec<u8>) -> Self {
        Self {
            value: Zeroizing::new(value),
            secret: true,
        }
    }

    pub fn value(&self) -> &[u8] {
        &self.value
    }

    pub fn is_secret(&self) -> bool {
        self.secret
    }
}

/// A value that is not secret shows in full, in `Hex`; a secret one shows only its length.
impl fmt::Debug for Extension {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.secret {
            false => write!(formatter, "{:?}", encoding::hex(&self.value)),
            true => write!(formatter, "[REDACTED; {} bytes]", self.value.len()),
        }
    }
}

/// A valid set of extensions, ordered by name. The empty set is no extensions.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Extensions(BTreeMap<String, Extension>);

impl Extensions {
    /// No extensions.
    pub const fn none() -> Self {
        Self(BTreeMap::new())
    }

    /// The set `entries` holds, if it meets every rule of extensions.
    pub fn new(entries: BTreeMap<String, Extension>) -> Result<Self, ExtensionError> {
        if u32::try_from(entries.len()).is_err() {
            return Err(ExtensionError::TooMany);
        }
        for (name, extension) in &entries {
            if !is_name(name) {
                return Err(ExtensionError::Name(name.clone()));
            }
            if u32::try_from(extension.value.len()).is_err() {
                return Err(ExtensionError::Value(name.clone()));
            }
        }
        Ok(Self(entries))
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn get(&self, name: &str) -> Option<&Extension> {
        self.0.get(name)
    }

    /// Every extension, in ascending order of name.
    pub fn iter(&self) -> impl Iterator<Item = (&str, &Extension)> {
        self.0
            .iter()
            .map(|(name, extension)| (name.as_str(), extension))
    }

    /// Whether any extension is secret.
    pub fn has_secret(&self) -> bool {
        self.0.values().any(Extension::is_secret)
    }

    /// `Extensions(extensions)`, or nothing for the empty set, in a buffer cleared when dropped.
    pub fn encode(&self) -> Zeroizing<Vec<u8>> {
        let mut out = Zeroizing::new(Vec::new());
        if self.is_empty() {
            return out;
        }
        let fits = "a valid set fits every U32";
        out.extend_from_slice(&u32::try_from(self.0.len()).expect(fits).to_be_bytes());
        for (name, extension) in &self.0 {
            encoding::prefixed(&mut out, name.as_bytes()).expect(fits);
            out.push(u8::from(extension.secret));
            encoding::prefixed(&mut out, &extension.value).expect(fits);
        }
        out
    }

    /// The set `bytes` encodes: empty for no bytes, else `Extensions` of a valid set.
    pub fn parse(bytes: &[u8]) -> Result<Self, ExtensionError> {
        if bytes.is_empty() {
            return Ok(Self::none());
        }
        let malformed = |_| ExtensionError::Malformed;
        let mut reader = Reader::new(bytes);
        let count = reader.u32().map_err(malformed)?;
        if count == 0 {
            // The empty set is encoded as nothing.
            return Err(ExtensionError::Malformed);
        }
        let mut entries = BTreeMap::new();
        let mut last: Option<String> = None;
        for _ in 0..count {
            let name = core::str::from_utf8(reader.prefixed().map_err(malformed)?)
                .map_err(|_| ExtensionError::Malformed)?;
            let name = String::from(name);
            if last.as_ref().is_some_and(|last| *last >= name) {
                return Err(ExtensionError::Order);
            }
            let secret = match reader.u8().map_err(malformed)? {
                0 => false,
                1 => true,
                _ => return Err(ExtensionError::Malformed),
            };
            let value = reader.prefixed().map_err(malformed)?.to_vec();
            let extension = match secret {
                false => Extension::new(value),
                true => Extension::secret(value),
            };
            last = Some(name.clone());
            entries.insert(name, extension);
        }
        reader.finish().map_err(malformed)?;
        Self::new(entries)
    }
}

/// `extension-name`.
pub fn is_name(name: &str) -> bool {
    let bytes = name.as_bytes();
    let lower_alnum = |byte: &u8| byte.is_ascii_lowercase() || byte.is_ascii_digit();
    bytes.first().is_some_and(lower_alnum)
        && bytes
            .iter()
            .all(|byte| lower_alnum(byte) || matches!(byte, b'-' | b'_'))
        && u32::try_from(bytes.len()).is_ok()
}

/// Why a set of extensions is not valid.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExtensionError {
    /// More extensions than a `U32` counts.
    TooMany,
    /// This name is not an `extension-name`.
    Name(String),
    /// This extension's value is longer than a `U32` prefix allows.
    Value(String),
    /// The names are not in strictly ascending order.
    Order,
    Malformed,
}

impl fmt::Display for ExtensionError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TooMany => formatter.write_str("more extensions than a U32 counts"),
            Self::Name(name) => write!(
                formatter,
                "extension name {name:?} must be a-z, 0-9, `-`, and `_`, starting with a letter \
                 or digit"
            ),
            Self::Value(name) => write!(
                formatter,
                "extension {name} is longer than a U32 prefix allows"
            ),
            Self::Order => formatter.write_str("extensions must be in ascending order of name"),
            Self::Malformed => formatter.write_str("extensions have an invalid encoding"),
        }
    }
}

#[cfg(test)]
mod tests {
    use alloc::{format, vec::Vec};

    use super::*;

    fn set(entries: &[(&str, &[u8], bool)]) -> Extensions {
        Extensions::new(
            entries
                .iter()
                .map(|(name, value, secret)| {
                    let value = value.to_vec();
                    let extension = match secret {
                        false => Extension::new(value),
                        true => Extension::secret(value),
                    };
                    (String::from(*name), extension)
                })
                .collect(),
        )
        .unwrap()
    }

    #[test]
    fn extensions_round_trip_in_name_order_and_the_empty_set_is_nothing() {
        let extensions = set(&[
            ("zeta", b"", false),
            ("alpha_1", b"one", true),
            ("m-2", &[0, 255], false),
        ]);
        let bytes = extensions.encode();
        assert_eq!(&bytes[..4], &3u32.to_be_bytes());
        // Text(name), then the secret flag, then Prefixed(value).
        assert_eq!(&bytes[4..20], b"\0\0\0\x07alpha_1\x01\0\0\0\x03");
        assert_eq!(Extensions::parse(&bytes), Ok(extensions.clone()));
        let names: Vec<_> = extensions.iter().map(|(name, _)| name).collect();
        assert_eq!(names, ["alpha_1", "m-2", "zeta"]);
        assert!(extensions.has_secret());
        assert!(extensions.get("alpha_1").unwrap().is_secret());
        assert!(!extensions.get("m-2").unwrap().is_secret());

        assert!(Extensions::none().encode().is_empty());
        assert_eq!(Extensions::parse(&[]), Ok(Extensions::none()));
        assert_eq!(
            Extensions::parse(&0u32.to_be_bytes()),
            Err(ExtensionError::Malformed)
        );
    }

    #[test]
    fn only_secret_values_are_redacted() {
        let extensions = set(&[("open", b"hi", false), ("shut", b"hush", true)]);
        let shown = format!("{extensions:?}");
        assert!(shown.contains("\"open\": \"6869\""), "{shown}");
        assert!(shown.contains("\"shut\": [REDACTED; 4 bytes]"), "{shown}");
        assert!(!shown.contains("68757368"), "{shown}");
    }

    #[test]
    fn names_and_lengths_bound_only_by_the_encoding() {
        let long = "a".repeat(1000);
        let many: Vec<_> = (0..1000).map(|index| format!("e{index:04}")).collect();
        let entries: Vec<(&str, &[u8], bool)> = many
            .iter()
            .map(|name| (name.as_str(), &b""[..], false))
            .chain([(long.as_str(), &[7; 70_000][..], false)])
            .collect();
        let extensions = set(&entries);
        assert_eq!(Extensions::parse(&extensions.encode()), Ok(extensions));
    }

    #[test]
    fn names_flags_order_and_encodings_outside_the_rules_are_refused() {
        for name in ["", "Upper", "-lead", "_lead", "has.dot", "has space", "é"] {
            let entries = [(String::from(name), Extension::new(Vec::new()))].into();
            assert!(matches!(
                Extensions::new(entries),
                Err(ExtensionError::Name(_))
            ));
        }
        assert!(is_name("9-_"));

        let entry = |name: &[u8], secret: u8| {
            let mut out = Vec::new();
            encoding::prefixed(&mut out, name).unwrap();
            out.push(secret);
            encoding::prefixed(&mut out, b"").unwrap();
            out
        };
        let one = |entry: Vec<u8>| [&1u32.to_be_bytes()[..], &entry].concat();
        let unordered = [&2u32.to_be_bytes()[..], &entry(b"b", 0), &entry(b"a", 0)].concat();
        assert_eq!(Extensions::parse(&unordered), Err(ExtensionError::Order));
        let repeated = [&2u32.to_be_bytes()[..], &entry(b"a", 0), &entry(b"a", 0)].concat();
        assert_eq!(Extensions::parse(&repeated), Err(ExtensionError::Order));
        assert_eq!(
            Extensions::parse(&one(entry(b"a", 2))),
            Err(ExtensionError::Malformed)
        );
        let trailing = [&set(&[("a", b"", false)]).encode()[..], b"x"].concat();
        assert_eq!(Extensions::parse(&trailing), Err(ExtensionError::Malformed));
        assert!(matches!(
            Extensions::parse(&one(entry(b"A", 0))),
            Err(ExtensionError::Name(_))
        ));
    }
}
