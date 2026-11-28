// SPDX-License-Identifier: BUSL-1.1
//! The extensions of `spec/extensions.md`: data that layers built on Portal carry in a
//! community's manifest or a group's `portal.key`, and that no step reads.

use alloc::{collections::BTreeMap, string::String, vec::Vec};
use core::fmt;

use crate::encoding::{self, Reader};

/// The most extensions one set holds.
pub const MAX_EXTENSIONS: usize = 256;
/// The longest extension name, in bytes.
pub const MAX_NAME_BYTES: usize = 64;
/// The longest extension value, in bytes.
pub const MAX_VALUE_BYTES: usize = 1 << 20;

/// A valid set of extensions, ordered by name. The empty set is no extensions.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Extensions(BTreeMap<String, Vec<u8>>);

impl Extensions {
    /// No extensions.
    pub const fn none() -> Self {
        Self(BTreeMap::new())
    }

    /// The set `entries` holds, if it meets every rule of extensions.
    pub fn new(entries: BTreeMap<String, Vec<u8>>) -> Result<Self, ExtensionError> {
        if entries.len() > MAX_EXTENSIONS {
            return Err(ExtensionError::TooMany);
        }
        for (name, value) in &entries {
            if !is_name(name) {
                return Err(ExtensionError::Name(name.clone()));
            }
            if value.len() > MAX_VALUE_BYTES {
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

    pub fn get(&self, name: &str) -> Option<&[u8]> {
        self.0.get(name).map(Vec::as_slice)
    }

    /// Every extension, in ascending order of name.
    pub fn iter(&self) -> impl Iterator<Item = (&str, &[u8])> {
        self.0
            .iter()
            .map(|(name, value)| (name.as_str(), value.as_slice()))
    }

    /// `Extensions(extensions)`, or nothing for the empty set.
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::new();
        if self.is_empty() {
            return out;
        }
        let fits = "a valid set fits every prefix";
        out.extend_from_slice(&(self.0.len() as u32).to_be_bytes());
        for (name, value) in &self.0 {
            encoding::prefixed(&mut out, name.as_bytes()).expect(fits);
            encoding::prefixed(&mut out, value).expect(fits);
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
        let count = reader.u32().map_err(malformed)? as usize;
        if count == 0 {
            // The empty set is encoded as nothing.
            return Err(ExtensionError::Malformed);
        }
        if count > MAX_EXTENSIONS {
            return Err(ExtensionError::TooMany);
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
            let value = reader.prefixed().map_err(malformed)?.to_vec();
            last = Some(name.clone());
            entries.insert(name, value);
        }
        reader.finish().map_err(malformed)?;
        Self::new(entries)
    }
}

/// `extension-name`.
pub fn is_name(name: &str) -> bool {
    let bytes = name.as_bytes();
    let lower_alnum = |byte: &u8| byte.is_ascii_lowercase() || byte.is_ascii_digit();
    (1..=MAX_NAME_BYTES).contains(&bytes.len())
        && bytes.first().is_some_and(lower_alnum)
        && bytes
            .iter()
            .all(|byte| lower_alnum(byte) || matches!(byte, b'-' | b'_'))
}

/// Why a set of extensions is not valid.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExtensionError {
    TooMany,
    /// This name is not an `extension-name`.
    Name(String),
    /// This extension's value is too long.
    Value(String),
    /// The names are not in strictly ascending order.
    Order,
    Malformed,
}

impl fmt::Display for ExtensionError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TooMany => write!(formatter, "at most {MAX_EXTENSIONS} extensions"),
            Self::Name(name) => write!(
                formatter,
                "extension name {name:?} must be 1..{MAX_NAME_BYTES} of a-z, 0-9, `-`, and `_`, \
                 starting with a letter or digit"
            ),
            Self::Value(name) => write!(
                formatter,
                "extension {name} must be at most {MAX_VALUE_BYTES} bytes"
            ),
            Self::Order => formatter.write_str("extensions must be in ascending order of name"),
            Self::Malformed => formatter.write_str("extensions have an invalid encoding"),
        }
    }
}

#[cfg(test)]
mod tests {
    use alloc::{vec, vec::Vec};

    use super::*;

    fn set(entries: &[(&str, &[u8])]) -> Extensions {
        Extensions::new(
            entries
                .iter()
                .map(|(name, value)| (String::from(*name), value.to_vec()))
                .collect(),
        )
        .unwrap()
    }

    #[test]
    fn extensions_round_trip_in_name_order_and_the_empty_set_is_nothing() {
        let extensions = set(&[("zeta", b""), ("alpha_1", b"one"), ("m-2", &[0, 255])]);
        let bytes = extensions.encode();
        assert_eq!(&bytes[..4], &3u32.to_be_bytes());
        assert_eq!(&bytes[4..15], b"\0\0\0\x07alpha_1");
        assert_eq!(Extensions::parse(&bytes), Ok(extensions.clone()));
        let names: Vec<_> = extensions.iter().map(|(name, _)| name).collect();
        assert_eq!(names, ["alpha_1", "m-2", "zeta"]);

        assert!(Extensions::none().encode().is_empty());
        assert_eq!(Extensions::parse(&[]), Ok(Extensions::none()));
        assert_eq!(
            Extensions::parse(&0u32.to_be_bytes()),
            Err(ExtensionError::Malformed)
        );
    }

    #[test]
    fn names_values_order_and_encodings_outside_the_rules_are_refused() {
        for name in [
            "",
            "Upper",
            "-lead",
            "has.dot",
            "has space",
            &"a".repeat(65),
        ] {
            let entries = [(String::from(name), Vec::new())].into();
            assert!(matches!(
                Extensions::new(entries),
                Err(ExtensionError::Name(_))
            ));
        }
        assert!(is_name(&"a".repeat(64)) && is_name("9-_"));
        let long = [(String::from("big"), vec![0; MAX_VALUE_BYTES + 1])].into();
        assert_eq!(
            Extensions::new(long),
            Err(ExtensionError::Value(String::from("big")))
        );
        let many = (0..=MAX_EXTENSIONS)
            .map(|index| (alloc::format!("e{index}"), Vec::new()))
            .collect();
        assert_eq!(Extensions::new(many), Err(ExtensionError::TooMany));

        let entry = |name: &[u8]| {
            let mut out = Vec::new();
            encoding::prefixed(&mut out, name).unwrap();
            encoding::prefixed(&mut out, b"").unwrap();
            out
        };
        let unordered = [&2u32.to_be_bytes()[..], &entry(b"b"), &entry(b"a")].concat();
        assert_eq!(Extensions::parse(&unordered), Err(ExtensionError::Order));
        let repeated = [&2u32.to_be_bytes()[..], &entry(b"a"), &entry(b"a")].concat();
        assert_eq!(Extensions::parse(&repeated), Err(ExtensionError::Order));
        let trailing = [&set(&[("a", b"")]).encode()[..], b"x"].concat();
        assert_eq!(Extensions::parse(&trailing), Err(ExtensionError::Malformed));
        let bad_name = [&1u32.to_be_bytes()[..], &entry(b"A")].concat();
        assert!(matches!(
            Extensions::parse(&bad_name),
            Err(ExtensionError::Name(_))
        ));
    }
}
