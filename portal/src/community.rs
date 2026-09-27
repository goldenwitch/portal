use std::fmt;

use semver::Version;
use sha2::{Digest, Sha256};
use toml::Value;

pub const COMMUNITY_HASH_STRATEGY: &str = "sha256-portal-manifest";
const HASH_DOMAIN: &[u8] = b"portal.community.manifest";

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
        if strategy != COMMUNITY_HASH_STRATEGY {
            return Err(CommunityManifestError::UnsupportedHashStrategy(
                strategy.to_owned(),
            ));
        }

        let canonical = canonical_manifest_bytes(document)?;
        let length = u64::try_from(canonical.len())
            .map_err(|_| CommunityManifestError::CanonicalValueTooLarge)?;
        let mut hasher = Sha256::new();
        hasher.update((HASH_DOMAIN.len() as u32).to_be_bytes());
        hasher.update(HASH_DOMAIN);
        hasher.update(length.to_be_bytes());
        hasher.update(canonical);
        Ok(Self {
            version,
            hash: hasher.finalize().into(),
        })
    }

    pub fn verify(document: &Value) -> Result<Self, CommunityManifestError> {
        let identity = Self::calculate(document)?;
        let supplied = document
            .get("manifest")
            .and_then(|manifest| manifest.get("community_hash"))
            .and_then(Value::as_str)
            .ok_or(CommunityManifestError::MissingCommunityHash)?;
        if supplied.len() != 64
            || !supplied
                .bytes()
                .all(|byte| byte.is_ascii_digit() || matches!(byte, b'a'..=b'f'))
        {
            return Err(CommunityManifestError::InvalidCommunityHash);
        }
        if supplied != identity.hash_hex() {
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
        encode_hex(&self.hash)
    }
}

fn canonical_manifest_bytes(document: &Value) -> Result<Vec<u8>, CommunityManifestError> {
    let mut value = document.clone();
    let root = value
        .as_table_mut()
        .ok_or(CommunityManifestError::InvalidDocument)?;
    root.remove("analysis");
    root.remove("derived");
    let manifest = root
        .get_mut("manifest")
        .and_then(Value::as_table_mut)
        .ok_or(CommunityManifestError::InvalidDocument)?;
    manifest.remove("community_hash");

    sort_string_set(&mut value, "protocol.tls.key_exchange")?;
    sort_string_set(&mut value, "protocol.tls.cipher_suites")?;
    sort_integer_set(&mut value, "protocol.bootstrap_address_families")?;
    let mut output = Vec::new();
    encode_value(&value, &mut output)?;
    Ok(output)
}

fn sort_string_set(root: &mut Value, path: &str) -> Result<(), CommunityManifestError> {
    let value = value_at_mut(root, path);
    let Some(value) = value else {
        return Ok(());
    };
    let values = value
        .as_array_mut()
        .ok_or(CommunityManifestError::InvalidCanonicalValue)?;
    if values.iter().any(|value| value.as_str().is_none()) {
        return Err(CommunityManifestError::InvalidCanonicalValue);
    }
    values.sort_by(|left, right| left.as_str().cmp(&right.as_str()));
    Ok(())
}

fn sort_integer_set(root: &mut Value, path: &str) -> Result<(), CommunityManifestError> {
    let value = value_at_mut(root, path);
    let Some(value) = value else {
        return Ok(());
    };
    let values = value
        .as_array_mut()
        .ok_or(CommunityManifestError::InvalidCanonicalValue)?;
    if values.iter().any(|value| value.as_integer().is_none()) {
        return Err(CommunityManifestError::InvalidCanonicalValue);
    }
    values.sort_by_key(|value| value.as_integer());
    Ok(())
}

fn value_at_mut<'a>(root: &'a mut Value, path: &str) -> Option<&'a mut Value> {
    let mut components = path.split('.').peekable();
    let mut current = root;
    while let Some(component) = components.next() {
        current = current.as_table_mut()?.get_mut(component)?;
        if components.peek().is_none() {
            return Some(current);
        }
    }
    None
}

fn encode_value(value: &Value, output: &mut Vec<u8>) -> Result<(), CommunityManifestError> {
    match value {
        Value::String(value) => {
            output.push(1);
            encode_bytes(value.as_bytes(), output)?;
        }
        Value::Integer(value) => {
            output.push(2);
            output.extend_from_slice(&value.to_be_bytes());
        }
        Value::Float(value) if value.is_finite() => {
            output.push(3);
            let bits = if *value == 0.0 { 0 } else { value.to_bits() };
            output.extend_from_slice(&bits.to_be_bytes());
        }
        Value::Float(_) => return Err(CommunityManifestError::InvalidCanonicalValue),
        Value::Boolean(value) => {
            output.push(4);
            output.push(u8::from(*value));
        }
        Value::Datetime(value) => {
            output.push(5);
            encode_bytes(value.to_string().as_bytes(), output)?;
        }
        Value::Array(values) => {
            output.push(6);
            encode_count(values.len(), output)?;
            for value in values {
                encode_value(value, output)?;
            }
        }
        Value::Table(values) => {
            output.push(7);
            encode_count(values.len(), output)?;
            let mut entries: Vec<_> = values.iter().collect();
            entries.sort_by(|left, right| left.0.cmp(right.0));
            for (key, value) in entries {
                encode_bytes(key.as_bytes(), output)?;
                encode_value(value, output)?;
            }
        }
    }
    Ok(())
}

fn encode_count(count: usize, output: &mut Vec<u8>) -> Result<(), CommunityManifestError> {
    let count = u32::try_from(count).map_err(|_| CommunityManifestError::CanonicalValueTooLarge)?;
    output.extend_from_slice(&count.to_be_bytes());
    Ok(())
}

fn encode_bytes(bytes: &[u8], output: &mut Vec<u8>) -> Result<(), CommunityManifestError> {
    encode_count(bytes.len(), output)?;
    output.extend_from_slice(bytes);
    Ok(())
}

fn encode_hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut output = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        output.push(HEX[(byte >> 4) as usize] as char);
        output.push(HEX[(byte & 0x0f) as usize] as char);
    }
    output
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn canonical_hash_ignores_toml_formatting_and_derived_data() {
        let first: Value = toml::from_str(
            r#"
            [manifest]
            version = "1.2.3"
            hash_strategy = "sha256-portal-manifest"
            community_hash = ""
            [community]
            q = 0.25
            [local_bounds]
            leaf_lifetime = [60, 3600]
            [protocol.tls]
            key_exchange = ["X25519", "secp256r1"]
            cipher_suites = ["TLS_AES_128_GCM_SHA256", "TLS_CHACHA20_POLY1305_SHA256"]
            [[dropspots]]
            name = "east"
            "#,
        )
        .unwrap();
        let second: Value = toml::from_str(
            r#"[protocol.tls]
cipher_suites=["TLS_CHACHA20_POLY1305_SHA256","TLS_AES_128_GCM_SHA256"]
key_exchange=["secp256r1","X25519"]
[[dropspots]]
name="east"
[local_bounds]
leaf_lifetime=[60,3600]
[community]
q=0.25
[manifest]
hash_strategy="sha256-portal-manifest"
community_hash=""
version="1.2.3"
[derived]
quorum_dropspot_count=1
[analysis]
assumed_active_pitcher_count=99
"#,
        )
        .unwrap();

        assert_eq!(
            CommunityManifestIdentity::calculate(&first).unwrap().hash(),
            CommunityManifestIdentity::calculate(&second)
                .unwrap()
                .hash()
        );
    }

    #[test]
    fn manifest_setting_changes_community_hash() {
        let mut value: Value = toml::from_str(
            "[manifest]\nversion='1.0.0'\nhash_strategy='sha256-portal-manifest'\n[community]\nq=0.25\n",
        )
        .unwrap();
        let initial = CommunityManifestIdentity::calculate(&value).unwrap();
        value["community"]["q"] = Value::Float(0.5);
        let modified = CommunityManifestIdentity::calculate(&value).unwrap();
        assert_ne!(initial.hash(), modified.hash());
    }
}
