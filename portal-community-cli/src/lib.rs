use portal::manifest::{
    Bound, Community, Dropspot, Host, LocalBounds, Manifest, ManifestError, ManifestSettings,
    Quorum, Version,
};
use toml::{Table, Value};

pub const DRAFT_TEMPLATE: &str = include_str!("../examples/community.toml");

const DROPSPOT_KEYS: [&str; 4] = ["name", "storage_id", "host", "fault_domain"];
const COMMUNITY_KEYS: [&str; 13] = [
    "slots_per_dropspot",
    "slot_size_bytes",
    "required_contiguous_rounds",
    "round_period_ms",
    "round_gap_limit_ms",
    "mean_poll_interval_ms",
    "dial_address_limit",
    "request_deadline_ms",
    "well_known_port",
    "ip_literal_sni",
    "write_path",
    "read_path",
    "quorum",
];
const BOUND_KEYS: [&str; 3] = ["minimum", "maximum", "observable"];

/// Turns a complete draft into a manifest whose settings satisfy relation 2 for
/// `assumed_active_pitchers`.
pub fn mint(draft: &Value, assumed_active_pitchers: u64) -> Result<Manifest, Vec<String>> {
    let manifest = Manifest::new(settings_from_draft(draft)?).map_err(error_messages)?;
    check_feasibility(&manifest, assumed_active_pitchers)?;
    Ok(manifest)
}

/// Reads an editable TOML draft, reporting every missing, malformed, or unknown field.
pub fn settings_from_draft(draft: &Value) -> Result<ManifestSettings, Vec<String>> {
    let mut reader = DraftReader::default();
    match reader.settings(draft) {
        Some(settings) if reader.errors.is_empty() => Ok(settings),
        _ => Err(reader.errors),
    }
}

pub fn error_messages(error: ManifestError) -> Vec<String> {
    match error {
        ManifestError::Constraints(violations) => violations,
        syntax @ ManifestError::Syntax { .. } => vec![syntax.to_string()],
    }
}

/// Relation 2: the expected number of Dropspots still holding a pitch exceeds the quorum.
pub fn check_feasibility(
    manifest: &Manifest,
    assumed_active_pitchers: u64,
) -> Result<(), Vec<String>> {
    let community = &manifest.settings().community;
    let expected_writes = assumed_active_pitchers as f64 * community.mean_poll_interval_ms as f64
        / community.round_period_ms as f64;
    let expected_surviving = manifest.dropspot_count() as f64
        * (1.0 - 1.0 / community.slots_per_dropspot as f64).powf(expected_writes);
    let quorum = manifest.quorum_dropspot_count();
    if expected_surviving > quorum as f64 {
        return Ok(());
    }
    Err(vec![format!(
        "relation 2 fails for {assumed_active_pitchers} active pitchers: expected {expected_surviving:.3} Dropspots to retain a pitch, which must exceed quorum {quorum}"
    )])
}

pub fn fault_domain_warnings(manifest: &Manifest) -> Vec<String> {
    let dropspots = &manifest.settings().dropspots;
    let mut domains = Vec::new();
    for dropspot in dropspots {
        let Some(domain) = &dropspot.fault_domain else {
            return vec![
                "one or more Dropspot fault domains are unspecified; independent failure domains cannot be assessed"
                    .to_owned(),
            ];
        };
        if !domains.contains(&domain) {
            domains.push(domain);
        }
    }
    if domains.len() < dropspots.len() {
        return vec![format!(
            "{} Dropspot indexes share fault domains; quorum counts indexes, not fault domains",
            dropspots.len() - domains.len()
        )];
    }
    Vec::new()
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

#[derive(Default)]
struct DraftReader {
    errors: Vec<String>,
}

impl DraftReader {
    fn settings(&mut self, draft: &Value) -> Option<ManifestSettings> {
        let Some(root) = draft.as_table() else {
            self.errors
                .push("the draft must be a TOML table".to_owned());
            return None;
        };
        self.only_keys(
            root,
            "",
            &["manifest", "dropspots", "community", "local_bounds"],
        );

        let version = self
            .table(root, "", "manifest", &["version"])
            .and_then(|manifest| {
                let text = self.string(manifest, "manifest", "version")?;
                let version = Version::parse(text);
                if version.is_none() {
                    self.errors
                        .push("manifest.version must be MAJOR.MINOR.PATCH".to_owned());
                }
                version
            });
        let dropspots = self.dropspots(root);
        let community = self
            .table(root, "", "community", &COMMUNITY_KEYS)
            .and_then(|community| self.community(community));
        let local_bounds = self
            .table(root, "", "local_bounds", &LocalBounds::NAMES)
            .and_then(|bounds| self.local_bounds(bounds));

        Some(ManifestSettings {
            version: version?,
            dropspots: dropspots?,
            community: community?,
            local_bounds: local_bounds?,
        })
    }

    fn dropspots(&mut self, root: &Table) -> Option<Vec<Dropspot>> {
        let Some(entries) = root.get("dropspots").and_then(Value::as_array) else {
            self.errors
                .push("dropspots must be an array of tables".to_owned());
            return None;
        };
        let mut dropspots = Vec::with_capacity(entries.len());
        for (index, entry) in entries.iter().enumerate() {
            let prefix = format!("dropspots[{index}]");
            let Some(entry) = entry.as_table() else {
                self.errors.push(format!("{prefix} must be a table"));
                continue;
            };
            self.only_keys(entry, &prefix, &DROPSPOT_KEYS);
            let name = self.string(entry, &prefix, "name").map(str::to_owned);
            let storage_id = self.string(entry, &prefix, "storage_id").map(str::to_owned);
            let host = self.string(entry, &prefix, "host").and_then(|text| {
                let host = Host::parse(text);
                if host.is_none() {
                    self.errors.push(format!(
                        "{prefix}.host must be a lowercase DNS name, dotted IPv4 address, or bracketed canonical IPv6 address"
                    ));
                }
                host
            });
            let fault_domain = match entry.get("fault_domain") {
                None => None,
                Some(Value::String(domain)) if domain.is_empty() => None,
                Some(Value::String(domain)) => Some(domain.clone()),
                Some(_) => {
                    self.errors
                        .push(format!("{prefix}.fault_domain must be a string"));
                    None
                }
            };
            if let (Some(name), Some(storage_id), Some(host)) = (name, storage_id, host) {
                dropspots.push(Dropspot {
                    name,
                    storage_id,
                    host,
                    fault_domain,
                });
            }
        }
        (dropspots.len() == entries.len()).then_some(dropspots)
    }

    fn community(&mut self, table: &Table) -> Option<Community> {
        let prefix = "community";
        let slots_per_dropspot = self.uint(table, prefix, "slots_per_dropspot");
        let slot_size_bytes = self.uint(table, prefix, "slot_size_bytes");
        let required_contiguous_rounds = self.uint(table, prefix, "required_contiguous_rounds");
        let round_period_ms = self.uint(table, prefix, "round_period_ms");
        let round_gap_limit_ms = self.uint(table, prefix, "round_gap_limit_ms");
        let mean_poll_interval_ms = self.uint(table, prefix, "mean_poll_interval_ms");
        let dial_address_limit = self.narrow(table, prefix, "dial_address_limit");
        let request_deadline_ms = self.uint(table, prefix, "request_deadline_ms");
        let well_known_port = self.narrow(table, prefix, "well_known_port");
        let ip_literal_sni = self
            .string(table, prefix, "ip_literal_sni")
            .map(str::to_owned);
        let write_path = self.string(table, prefix, "write_path").map(str::to_owned);
        let read_path = self.string(table, prefix, "read_path").map(str::to_owned);
        let quorum = self
            .table(table, prefix, "quorum", &["numerator", "denominator"])
            .and_then(|quorum| {
                let numerator = self.uint(quorum, "community.quorum", "numerator");
                let denominator = self.uint(quorum, "community.quorum", "denominator");
                Some(Quorum {
                    numerator: numerator?,
                    denominator: denominator?,
                })
            });

        Some(Community {
            slots_per_dropspot: slots_per_dropspot?,
            slot_size_bytes: slot_size_bytes?,
            required_contiguous_rounds: required_contiguous_rounds?,
            round_period_ms: round_period_ms?,
            round_gap_limit_ms: round_gap_limit_ms?,
            mean_poll_interval_ms: mean_poll_interval_ms?,
            dial_address_limit: dial_address_limit?,
            request_deadline_ms: request_deadline_ms?,
            well_known_port: well_known_port?,
            ip_literal_sni: ip_literal_sni?,
            write_path: write_path?,
            read_path: read_path?,
            quorum: quorum?,
        })
    }

    fn local_bounds(&mut self, table: &Table) -> Option<LocalBounds> {
        let bounds: Vec<Option<Bound>> = LocalBounds::NAMES
            .iter()
            .map(|name| {
                let prefix = format!("local_bounds.{name}");
                let bound = self.table(table, "local_bounds", name, &BOUND_KEYS)?;
                let minimum = self.uint(bound, &prefix, "minimum");
                let maximum = self.uint(bound, &prefix, "maximum");
                let observable = self.boolean(bound, &prefix, "observable");
                Some(Bound {
                    minimum: minimum?,
                    maximum: maximum?,
                    observable: observable?,
                })
            })
            .collect();
        let bounds: Vec<Bound> = bounds.into_iter().collect::<Option<_>>()?;
        Some(LocalBounds::from_ordered(bounds.try_into().ok()?))
    }

    fn table<'a>(
        &mut self,
        parent: &'a Table,
        prefix: &str,
        key: &str,
        allowed: &[&str],
    ) -> Option<&'a Table> {
        let path = join(prefix, key);
        let Some(table) = parent.get(key).and_then(Value::as_table) else {
            self.errors.push(format!("{path} must be a table"));
            return None;
        };
        self.only_keys(table, &path, allowed);
        Some(table)
    }

    fn only_keys(&mut self, table: &Table, prefix: &str, allowed: &[&str]) {
        for key in table.keys() {
            if !allowed.contains(&key.as_str()) {
                self.errors
                    .push(format!("{} is not a manifest setting", join(prefix, key)));
            }
        }
    }

    fn string<'a>(&mut self, table: &'a Table, prefix: &str, key: &str) -> Option<&'a str> {
        let value = table
            .get(key)
            .and_then(Value::as_str)
            .filter(|value| !value.is_empty());
        if value.is_none() {
            self.errors.push(format!("{}.{key} is required", prefix));
        }
        value
    }

    fn uint(&mut self, table: &Table, prefix: &str, key: &str) -> Option<u64> {
        let value = table
            .get(key)
            .and_then(Value::as_integer)
            .and_then(|value| u64::try_from(value).ok());
        if value.is_none() {
            self.errors
                .push(format!("{prefix}.{key} must be a non-negative integer"));
        }
        value
    }

    fn narrow<T: TryFrom<u64>>(&mut self, table: &Table, prefix: &str, key: &str) -> Option<T> {
        let value = self.uint(table, prefix, key)?;
        let narrowed = T::try_from(value).ok();
        if narrowed.is_none() {
            self.errors.push(format!("{prefix}.{key} is out of range"));
        }
        narrowed
    }

    fn boolean(&mut self, table: &Table, prefix: &str, key: &str) -> Option<bool> {
        let value = table.get(key).and_then(Value::as_bool);
        if value.is_none() {
            self.errors
                .push(format!("{prefix}.{key} must be true or false"));
        }
        value
    }
}

fn join(prefix: &str, key: &str) -> String {
    if prefix.is_empty() {
        key.to_owned()
    } else {
        format!("{prefix}.{key}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn template() -> Value {
        toml::from_str(DRAFT_TEMPLATE).unwrap()
    }

    fn filled_draft() -> Value {
        let mut draft = template();
        draft["manifest"]["version"] = Value::String("1.0.0".to_owned());
        for (index, dropspot) in draft["dropspots"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .enumerate()
        {
            dropspot["host"] = Value::String("dropspots.example.test".to_owned());
            dropspot["fault_domain"] = Value::String(format!("domain-{index}"));
        }
        let community = &mut draft["community"];
        community["required_contiguous_rounds"] = Value::Integer(3);
        community["round_period_ms"] = Value::Integer(1_000);
        community["round_gap_limit_ms"] = Value::Integer(5_000);
        community["mean_poll_interval_ms"] = Value::Integer(1_000);
        community["dial_address_limit"] = Value::Integer(8);
        community["quorum"]["numerator"] = Value::Integer(1);
        community["quorum"]["denominator"] = Value::Integer(4);
        for name in LocalBounds::NAMES {
            let bound = &mut draft["local_bounds"][name];
            let minimum = if name == "clock_skew_seconds" { 0 } else { 1 };
            bound["minimum"] = Value::Integer(minimum);
            bound["maximum"] = Value::Integer(3_600);
            bound["observable"] = Value::Boolean(false);
        }
        draft
    }

    #[test]
    fn the_template_reports_its_placeholders() {
        let errors = settings_from_draft(&template()).unwrap_err();
        for expected in [
            "manifest.version is required",
            "dropspots[0].host is required",
            "local_bounds.leaf_lifetime_seconds.observable must be true or false",
        ] {
            assert!(errors.iter().any(|error| error == expected), "{expected}");
        }
    }

    #[test]
    fn a_filled_draft_mints_a_manifest_that_parses_to_itself() {
        let manifest = mint(&filled_draft(), 1).unwrap();
        let parsed = Manifest::parse(manifest.as_bytes()).unwrap();

        assert_eq!(parsed, manifest);
        assert_eq!(manifest.dropspot_count(), 16);
        assert_eq!(manifest.quorum_dropspot_count(), 4);
        assert!(fault_domain_warnings(&manifest).is_empty());
        assert!(toml::from_str::<Value>(std::str::from_utf8(manifest.as_bytes()).unwrap()).is_ok());
    }

    #[test]
    fn a_minted_manifest_is_itself_a_complete_draft() {
        let manifest = mint(&filled_draft(), 1).unwrap();
        let reread: Value =
            toml::from_str(std::str::from_utf8(manifest.as_bytes()).unwrap()).unwrap();
        let errors = settings_from_draft(&reread).unwrap_err();
        assert!(errors
            .iter()
            .all(|error| error == "protocol is not a manifest setting"));
    }

    #[test]
    fn unknown_draft_settings_are_rejected() {
        let mut draft = filled_draft();
        draft["community"]
            .as_table_mut()
            .unwrap()
            .insert("slot_size".to_owned(), Value::Integer(4096));
        let errors = settings_from_draft(&draft).unwrap_err();
        assert!(errors
            .iter()
            .any(|error| error == "community.slot_size is not a manifest setting"));
    }

    #[test]
    fn relation_two_is_checked_for_the_assumed_pitcher_count() {
        let errors = mint(&filled_draft(), 1_000).unwrap_err();
        assert!(errors
            .iter()
            .any(|error| error.contains("relation 2 fails")));
    }

    #[test]
    fn constraint_violations_come_from_the_manifest() {
        let mut draft = filled_draft();
        let first = draft["dropspots"][0]["storage_id"].clone();
        draft["dropspots"][1]["storage_id"] = first;
        let errors = mint(&draft, 1).unwrap_err();
        assert!(errors
            .iter()
            .any(|error| error == "Dropspot storage ids must be distinct"));
    }

    #[test]
    fn shared_or_missing_fault_domains_warn() {
        let mut shared = filled_draft();
        for dropspot in shared["dropspots"].as_array_mut().unwrap() {
            dropspot["fault_domain"] = Value::String("shared".to_owned());
        }
        let manifest = mint(&shared, 1).unwrap();
        assert!(fault_domain_warnings(&manifest)[0].contains("share fault domains"));

        let mut missing = filled_draft();
        missing["dropspots"][0]["fault_domain"] = Value::String(String::new());
        let manifest = mint(&missing, 1).unwrap();
        assert!(fault_domain_warnings(&manifest)[0].contains("unspecified"));
    }
}
