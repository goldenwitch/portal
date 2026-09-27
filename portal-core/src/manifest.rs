//! The canonical community manifest identity defined in `spec/encoding.md`.

use alloc::{collections::BTreeMap, string::String, vec::Vec};
use core::fmt;

use sha2::{Digest, Sha256};

pub const HASH_STRATEGY: &str = "sha256-portal-manifest";

const DOMAIN: &[u8] = b"portal.community.manifest";
const EXCLUDED_TABLES: [&str; 2] = ["analysis", "derived"];
const SETS: [(&[&str], SetKind); 3] = [
    (&["protocol", "tls", "key_exchange"], SetKind::Strings),
    (&["protocol", "tls", "cipher_suites"], SetKind::Strings),
    (
        &["protocol", "bootstrap_address_families"],
        SetKind::Integers,
    ),
];

/// A manifest value; tables iterate in UTF-8 key byte order.
#[derive(Debug, Clone, PartialEq)]
pub enum ManifestValue {
    String(String),
    Integer(i64),
    Float(f64),
    Boolean(bool),
    Datetime(String),
    Array(Vec<ManifestValue>),
    Table(BTreeMap<String, ManifestValue>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ManifestHashError {
    NotATable,
    InvalidSet,
    NonFiniteFloat,
    TooLarge,
}

impl fmt::Display for ManifestHashError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::NotATable => "community manifest must be a table",
            Self::InvalidSet => "a set-valued manifest array holds the wrong value type",
            Self::NonFiniteFloat => "community manifest contains a non-finite float",
            Self::TooLarge => "community manifest is too large to hash canonically",
        })
    }
}

#[derive(Clone, Copy)]
enum SetKind {
    Strings,
    Integers,
}

pub fn community_hash(document: &ManifestValue) -> Result<[u8; 32], ManifestHashError> {
    let canonical = canonical_document(document)?;
    let mut encoded = Vec::new();
    encode(&canonical, &mut encoded)?;
    let encoded_length = u64::try_from(encoded.len()).map_err(|_| ManifestHashError::TooLarge)?;

    let mut hasher = Sha256::new();
    hasher.update(length_prefix(DOMAIN.len())?);
    hasher.update(DOMAIN);
    hasher.update(encoded_length.to_be_bytes());
    hasher.update(&encoded);
    Ok(hasher.finalize().into())
}

fn canonical_document(document: &ManifestValue) -> Result<ManifestValue, ManifestHashError> {
    let ManifestValue::Table(root) = document else {
        return Err(ManifestHashError::NotATable);
    };
    let mut root = root.clone();
    for table in EXCLUDED_TABLES {
        root.remove(table);
    }
    if let Some(ManifestValue::Table(manifest)) = root.get_mut("manifest") {
        manifest.remove("community_hash");
    }

    let mut canonical = ManifestValue::Table(root);
    for (path, kind) in SETS {
        if let Some(value) = value_at_mut(&mut canonical, path) {
            sort_set(value, kind)?;
        }
    }
    Ok(canonical)
}

fn value_at_mut<'a>(root: &'a mut ManifestValue, path: &[&str]) -> Option<&'a mut ManifestValue> {
    path.iter().try_fold(root, |value, key| match value {
        ManifestValue::Table(table) => table.get_mut(*key),
        _ => None,
    })
}

fn sort_set(value: &mut ManifestValue, kind: SetKind) -> Result<(), ManifestHashError> {
    let ManifestValue::Array(values) = value else {
        return Err(ManifestHashError::InvalidSet);
    };
    match kind {
        SetKind::Strings => {
            let mut strings = values
                .iter()
                .map(|value| match value {
                    ManifestValue::String(string) => Ok(string.clone()),
                    _ => Err(ManifestHashError::InvalidSet),
                })
                .collect::<Result<Vec<_>, _>>()?;
            strings.sort();
            *values = strings.into_iter().map(ManifestValue::String).collect();
        }
        SetKind::Integers => {
            let mut integers = values
                .iter()
                .map(|value| match value {
                    ManifestValue::Integer(integer) => Ok(*integer),
                    _ => Err(ManifestHashError::InvalidSet),
                })
                .collect::<Result<Vec<_>, _>>()?;
            integers.sort_unstable();
            *values = integers.into_iter().map(ManifestValue::Integer).collect();
        }
    }
    Ok(())
}

fn encode(value: &ManifestValue, output: &mut Vec<u8>) -> Result<(), ManifestHashError> {
    match value {
        ManifestValue::String(string) => {
            output.push(0x01);
            encode_bytes(string.as_bytes(), output)?;
        }
        ManifestValue::Integer(integer) => {
            output.push(0x02);
            output.extend_from_slice(&integer.to_be_bytes());
        }
        ManifestValue::Float(float) => {
            if !float.is_finite() {
                return Err(ManifestHashError::NonFiniteFloat);
            }
            output.push(0x03);
            // Negative zero encodes as positive zero.
            let bits = if *float == 0.0 { 0 } else { float.to_bits() };
            output.extend_from_slice(&bits.to_be_bytes());
        }
        ManifestValue::Boolean(boolean) => {
            output.push(0x04);
            output.push(u8::from(*boolean));
        }
        ManifestValue::Datetime(datetime) => {
            output.push(0x05);
            encode_bytes(datetime.as_bytes(), output)?;
        }
        ManifestValue::Array(values) => {
            output.push(0x06);
            output.extend_from_slice(&length_prefix(values.len())?);
            for value in values {
                encode(value, output)?;
            }
        }
        ManifestValue::Table(entries) => {
            output.push(0x07);
            output.extend_from_slice(&length_prefix(entries.len())?);
            for (key, value) in entries {
                encode_bytes(key.as_bytes(), output)?;
                encode(value, output)?;
            }
        }
    }
    Ok(())
}

fn encode_bytes(bytes: &[u8], output: &mut Vec<u8>) -> Result<(), ManifestHashError> {
    output.extend_from_slice(&length_prefix(bytes.len())?);
    output.extend_from_slice(bytes);
    Ok(())
}

fn length_prefix(length: usize) -> Result<[u8; 4], ManifestHashError> {
    u32::try_from(length)
        .map(u32::to_be_bytes)
        .map_err(|_| ManifestHashError::TooLarge)
}

#[cfg(test)]
mod tests {
    use alloc::{string::ToString, vec};

    use super::*;

    fn table(entries: &[(&str, ManifestValue)]) -> ManifestValue {
        ManifestValue::Table(
            entries
                .iter()
                .map(|(key, value)| (key.to_string(), value.clone()))
                .collect(),
        )
    }

    fn string(value: &str) -> ManifestValue {
        ManifestValue::String(value.to_string())
    }

    fn document(key_exchange: &[&str], extra: &[(&str, ManifestValue)]) -> ManifestValue {
        let mut entries = vec![
            (
                "manifest",
                table(&[("version", string("1.0.0")), ("community_hash", string(""))]),
            ),
            (
                "protocol",
                table(&[(
                    "tls",
                    table(&[(
                        "key_exchange",
                        ManifestValue::Array(
                            key_exchange.iter().map(|value| string(value)).collect(),
                        ),
                    )]),
                )]),
            ),
        ];
        entries.extend_from_slice(extra);
        table(&entries)
    }

    #[test]
    fn set_order_stored_hash_and_excluded_tables_do_not_change_the_hash() {
        let base = community_hash(&document(&["X25519", "secp256r1"], &[])).unwrap();
        let reordered = community_hash(&document(
            &["secp256r1", "X25519"],
            &[
                (
                    "analysis",
                    table(&[("assumed_active_pitcher_count", ManifestValue::Integer(9))]),
                ),
                (
                    "derived",
                    table(&[("quorum_dropspot_count", ManifestValue::Integer(4))]),
                ),
            ],
        ))
        .unwrap();
        assert_eq!(base, reordered);
    }

    #[test]
    fn any_hashed_value_changes_the_hash() {
        let base = community_hash(&document(&["X25519"], &[])).unwrap();
        let changed = community_hash(&document(
            &["X25519"],
            &[(
                "community",
                table(&[("slot_size_bytes", ManifestValue::Integer(4096))]),
            )],
        ))
        .unwrap();
        assert_ne!(base, changed);
    }

    #[test]
    fn negative_zero_hashes_as_zero_and_non_finite_floats_are_rejected() {
        let zero = community_hash(&table(&[("q", ManifestValue::Float(0.0))])).unwrap();
        let negative_zero = community_hash(&table(&[("q", ManifestValue::Float(-0.0))])).unwrap();
        assert_eq!(zero, negative_zero);
        assert_eq!(
            community_hash(&table(&[("q", ManifestValue::Float(f64::NAN))])),
            Err(ManifestHashError::NonFiniteFloat)
        );
    }

    #[test]
    fn a_set_holding_the_wrong_value_type_is_rejected() {
        let document = table(&[(
            "protocol",
            table(&[(
                "bootstrap_address_families",
                ManifestValue::Array(vec![string("4")]),
            )]),
        )]);
        assert_eq!(
            community_hash(&document),
            Err(ManifestHashError::InvalidSet)
        );
        assert_eq!(
            community_hash(&string("not a table")),
            Err(ManifestHashError::NotATable)
        );
    }
}
