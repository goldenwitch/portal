use std::fmt;

use portal_core::manifest::{community_hash, ManifestHashError, ManifestValue, HASH_STRATEGY};
use semver::Version;
use toml::Value;

pub const COMMUNITY_HASH_STRATEGY: &str = HASH_STRATEGY;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CommunityManifestError {
    InvalidDocument,
    InvalidVersion,
    MissingHashStrategy,
    UnsupportedHashStrategy(String),
    MissingCommunityHash,
    InvalidCommunityHash,
    CommunityHashMismatch,
    InvalidCanonicalValue,
    CanonicalValueTooLarge,
}

impl fmt::Display for CommunityManifestError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidDocument => formatter.write_str("community manifest must be a TOML table"),
            Self::InvalidVersion => {
                formatter.write_str("manifest.version must be a semantic version")
            }
            Self::MissingHashStrategy => {
                formatter.write_str("community manifest is missing manifest.hash_strategy")
            }
            Self::UnsupportedHashStrategy(strategy) => write!(
                formatter,
                "unsupported community hash strategy `{strategy}`"
            ),
            Self::MissingCommunityHash => formatter
                .write_str("community manifest has not been minted with manifest.community_hash"),
            Self::InvalidCommunityHash => formatter
                .write_str("manifest.community_hash must be 64 lowercase hexadecimal characters"),
            Self::CommunityHashMismatch => formatter.write_str(
                "manifest.community_hash does not match the canonical manifest contents",
            ),
            Self::InvalidCanonicalValue => formatter
                .write_str("community manifest contains a value unsupported by canonical hashing"),
            Self::CanonicalValueTooLarge => {
                formatter.write_str("community manifest is too large to hash canonically")
            }
        }
    }
}

impl std::error::Error for CommunityManifestError {}

impl From<ManifestHashError> for CommunityManifestError {
    fn from(error: ManifestHashError) -> Self {
        match error {
            ManifestHashError::NotATable => Self::InvalidDocument,
            ManifestHashError::InvalidSet | ManifestHashError::NonFiniteFloat => {
                Self::InvalidCanonicalValue
            }
            ManifestHashError::TooLarge => Self::CanonicalValueTooLarge,
        }
    }
}

/// A community's semantic version and its canonical 32-byte hash.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommunityManifestIdentity {
    version: Version,
    hash: [u8; 32],
}

impl CommunityManifestIdentity {
    pub fn calculate(document: &Value) -> Result<Self, CommunityManifestError> {
        let manifest = document
            .get("manifest")
            .and_then(Value::as_table)
            .ok_or(CommunityManifestError::InvalidDocument)?;
        let version = manifest
            .get("version")
            .and_then(Value::as_str)
            .and_then(|version| Version::parse(version).ok())
            .ok_or(CommunityManifestError::InvalidVersion)?;
        let strategy = manifest
            .get("hash_strategy")
            .and_then(Value::as_str)
            .ok_or(CommunityManifestError::MissingHashStrategy)?;
        if strategy != HASH_STRATEGY {
            return Err(CommunityManifestError::UnsupportedHashStrategy(
                strategy.to_owned(),
            ));
        }
        let hash = community_hash(&manifest_value(document))?;
        Ok(Self { version, hash })
    }

    pub fn verify(document: &Value) -> Result<Self, CommunityManifestError> {
        let identity = Self::calculate(document)?;
        let stored = document
            .get("manifest")
            .and_then(|manifest| manifest.get("community_hash"))
            .and_then(Value::as_str)
            .filter(|hash| !hash.is_empty())
            .ok_or(CommunityManifestError::MissingCommunityHash)?;
        if stored.len() != 64
            || !stored
                .bytes()
                .all(|byte| byte.is_ascii_digit() || matches!(byte, b'a'..=b'f'))
        {
            return Err(CommunityManifestError::InvalidCommunityHash);
        }
        if stored != identity.hash_hex() {
            return Err(CommunityManifestError::CommunityHashMismatch);
        }
        Ok(identity)
    }

    pub const fn version(&self) -> &Version {
        &self.version
    }

    pub const fn hash(&self) -> &[u8; 32] {
        &self.hash
    }

    pub fn hash_hex(&self) -> String {
        self.hash.iter().map(|byte| format!("{byte:02x}")).collect()
    }
}

fn manifest_value(value: &Value) -> ManifestValue {
    match value {
        Value::String(string) => ManifestValue::String(string.clone()),
        Value::Integer(integer) => ManifestValue::Integer(*integer),
        Value::Float(float) => ManifestValue::Float(*float),
        Value::Boolean(boolean) => ManifestValue::Boolean(*boolean),
        Value::Datetime(datetime) => ManifestValue::Datetime(datetime.to_string()),
        Value::Array(values) => ManifestValue::Array(values.iter().map(manifest_value).collect()),
        Value::Table(entries) => ManifestValue::Table(
            entries
                .iter()
                .map(|(key, value)| (key.clone(), manifest_value(value)))
                .collect(),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn toml_formatting_and_table_order_do_not_change_the_hash() {
        let first: Value = toml::from_str(
            r#"
            [manifest]
            version = "1.2.3"
            hash_strategy = "sha256-portal-manifest"
            community_hash = ""
            [community]
            q = 0.25
            [[dropspots]]
            name = "east"
            "#,
        )
        .unwrap();
        let second: Value = toml::from_str(
            r#"[[dropspots]]
name="east"
[community]
q=0.25
[manifest]
hash_strategy="sha256-portal-manifest"
community_hash=""
version="1.2.3"
"#,
        )
        .unwrap();

        assert_eq!(
            CommunityManifestIdentity::calculate(&first).unwrap(),
            CommunityManifestIdentity::calculate(&second).unwrap()
        );
    }

    #[test]
    fn verify_requires_a_minted_matching_hash() {
        let mut document: Value = toml::from_str(
            "[manifest]\nversion='1.0.0'\nhash_strategy='sha256-portal-manifest'\ncommunity_hash=''\n",
        )
        .unwrap();
        assert_eq!(
            CommunityManifestIdentity::verify(&document),
            Err(CommunityManifestError::MissingCommunityHash)
        );

        let identity = CommunityManifestIdentity::calculate(&document).unwrap();
        document["manifest"]["community_hash"] = Value::String(identity.hash_hex());
        assert_eq!(CommunityManifestIdentity::verify(&document), Ok(identity));

        document["manifest"]["version"] = Value::String("1.0.1".to_owned());
        assert_eq!(
            CommunityManifestIdentity::verify(&document),
            Err(CommunityManifestError::CommunityHashMismatch)
        );
    }
}
