use portal::{validate_manifest, CommunityManifestIdentity};
use toml::Value;

pub const DRAFT_TEMPLATE: &str = include_str!("../examples/community.toml");

#[derive(Debug, PartialEq, Eq)]
pub struct MintSummary {
    pub community_version: String,
    pub community_hash: String,
    pub dropspot_count: usize,
    pub quorum_dropspot_count: u64,
    pub warnings: Vec<String>,
}

/// Validates a complete draft and records its derived quorum count and community hash in place.
pub fn mint_document(document: &mut Value) -> Result<MintSummary, Vec<String>> {
    let report = validate_manifest(document);
    if !report.is_valid() {
        return Err(report.errors);
    }
    if is_minted(document) {
        return Err(vec![
            "community manifest is already minted; create a new SemVer community to change it"
                .to_owned(),
        ]);
    }
    let identity =
        CommunityManifestIdentity::calculate(document).map_err(|error| vec![error.to_string()])?;
    let quorum_dropspot_count = report
        .quorum_dropspot_count
        .expect("a valid manifest has a quorum count");

    let root = document
        .as_table_mut()
        .expect("a valid manifest is a table");
    let Some(derived) = root
        .entry("derived")
        .or_insert_with(|| Value::Table(toml::Table::new()))
        .as_table_mut()
    else {
        return Err(vec!["derived must be a table".to_owned()]);
    };
    derived.insert(
        "quorum_dropspot_count".to_owned(),
        Value::Integer(quorum_dropspot_count as i64),
    );
    root.get_mut("manifest")
        .and_then(Value::as_table_mut)
        .expect("a valid manifest has a manifest table")
        .insert(
            "community_hash".to_owned(),
            Value::String(identity.hash_hex()),
        );

    Ok(MintSummary {
        community_version: identity.version().to_string(),
        community_hash: identity.hash_hex(),
        dropspot_count: report.dropspot_count,
        quorum_dropspot_count,
        warnings: report.warnings,
    })
}

fn is_minted(document: &Value) -> bool {
    document
        .get("manifest")
        .and_then(|manifest| manifest.get("community_hash"))
        .and_then(Value::as_str)
        .is_some_and(|hash| !hash.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn template() -> Value {
        toml::from_str(DRAFT_TEMPLATE).unwrap()
    }

    #[test]
    fn template_is_parseable_and_reports_unresolved_fields() {
        let report = validate_manifest(&template());
        assert!(!report.is_valid());
        for expected in [
            "manifest.version",
            "community.required_contiguous_rounds must be positive",
            "local_bounds.leaf_lifetime_seconds.observable",
            "protocol.km.threshold_sharing_scheme",
        ] {
            assert!(
                report.errors.iter().any(|error| error.contains(expected)),
                "missing error for {expected}"
            );
        }
        assert!(!report
            .errors
            .iter()
            .any(|error| error.contains("fault_domain")));
        assert!(report
            .warnings
            .iter()
            .any(|warning| warning.contains("fault domains are unspecified")));
    }

    #[test]
    fn community_version_must_be_semver() {
        let mut document = template();
        document["manifest"]["version"] = Value::String("1".to_owned());

        let report = validate_manifest(&document);
        assert!(report
            .errors
            .iter()
            .any(|error| error.contains("manifest.version must be a semantic version")));
    }

    #[test]
    fn protocol_alternative_arrays_do_not_impose_order() {
        let mut document = template();
        document["protocol"]["tls"]["key_exchange"] = Value::Array(vec![
            Value::String("secp256r1".to_owned()),
            Value::String("X25519".to_owned()),
        ]);
        document["protocol"]["tls"]["cipher_suites"] = Value::Array(vec![
            Value::String("TLS_CHACHA20_POLY1305_SHA256".to_owned()),
            Value::String("TLS_AES_128_GCM_SHA256".to_owned()),
        ]);
        document["protocol"]["bootstrap_address_families"] =
            Value::Array(vec![Value::Integer(6), Value::Integer(4)]);

        let report = validate_manifest(&document);
        for path in [
            "protocol.tls.key_exchange",
            "protocol.tls.cipher_suites",
            "protocol.bootstrap_address_families",
        ] {
            assert!(
                !report.errors.iter().any(|error| error.contains(path)),
                "{path}"
            );
        }
    }
}
