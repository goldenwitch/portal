// SPDX-License-Identifier: BUSL-1.1
use std::collections::BTreeMap;

use portal::{
    core::{
        encoding,
        extensions::{Extension, Extensions},
    },
    manifest::{
        Community, Dropspot, Host, Lifecycle, Manifest, ManifestError, ManifestSettings, Quorum,
        Session, Version,
    },
};
use toml::{Table, Value};

/// An example community manifest source, as `portal-cli init` writes it.
pub const EXAMPLE_SOURCE: &str = include_str!("../examples/manifest.toml");

const DROPSPOT_KEYS: [&str; 1] = ["host"];
const COMMUNITY_KEYS: [&str; 16] = [
    "slots_per_dropspot",
    "slot_size_bytes",
    "dropspots_written_per_round",
    "dropspots_read_per_poll",
    "journal_entries",
    "opened_journal_entries",
    "window_rounds",
    "round_period_ms",
    "knock_lifetime_ms",
    "dial_address_limit",
    "request_deadline_ms",
    "well_known_port",
    "write_path",
    "read_path",
    "quorum",
    "round_quorum",
];

/// Turns a complete source into a manifest.
pub fn mint(source: &Value) -> Result<Manifest, Vec<String>> {
    Manifest::new(settings_from_source(source)?).map_err(error_messages)
}

/// Reads a manifest source, reporting every missing, malformed, or unknown field.
pub fn settings_from_source(source: &Value) -> Result<ManifestSettings, Vec<String>> {
    let mut reader = SourceReader::default();
    match reader.settings(source) {
        Some(settings) if reader.errors.is_empty() => Ok(settings),
        _ => Err(reader.errors),
    }
}

/// Reads a group's extensions from a source whose only table is `[extensions]`, as
/// `portal-cli mint-key --extensions` takes it.
pub fn extensions_from_source(source: &Value) -> Result<Extensions, Vec<String>> {
    let mut reader = SourceReader::default();
    let Some(root) = source.as_table() else {
        return Err(vec!["the source must be a TOML table".to_owned()]);
    };
    for key in root.keys().filter(|key| *key != "extensions") {
        reader
            .errors
            .push(format!("{key} is not a group extension source table"));
    }
    match reader.extensions(root) {
        Some(extensions) if reader.errors.is_empty() => Ok(extensions),
        _ => Err(reader.errors),
    }
}

pub fn error_messages(error: ManifestError) -> Vec<String> {
    match error {
        ManifestError::Constraints(violations) => violations,
        other => vec![other.to_string()],
    }
}

#[derive(Default)]
struct SourceReader {
    errors: Vec<String>,
}

impl SourceReader {
    fn settings(&mut self, source: &Value) -> Option<ManifestSettings> {
        let Some(root) = source.as_table() else {
            self.errors
                .push("the source must be a TOML table".to_owned());
            return None;
        };
        self.only_keys(
            root,
            "",
            &[
                "manifest",
                "dropspots",
                "community",
                "lifecycle",
                "session",
                "extensions",
            ],
        );

        let manifest = self.table(root, "", "manifest", &["name", "version"]);
        let name = manifest
            .and_then(|manifest| self.string(manifest, "manifest", "name"))
            .map(str::to_owned);
        let version = manifest.and_then(|manifest| {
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
        let lifecycle = self
            .table(root, "", "lifecycle", &Lifecycle::NAMES)
            .and_then(|lifecycle| self.lifecycle(lifecycle));
        let session = self
            .table(root, "", "session", &Session::NAMES)
            .and_then(|session| self.session(session));
        let extensions = self.extensions(root);

        Some(ManifestSettings {
            name: name?,
            version: version?,
            dropspots: dropspots?,
            community: community?,
            lifecycle: lifecycle?,
            session: session?,
            extensions: extensions?,
        })
    }

    /// The optional `[extensions]` table. Each value is a string, taken as its UTF-8 bytes, or
    /// a table holding `text = "..."` or lowercase hexadecimal `hex = "..."`, and optionally
    /// `secret = true`. A plain string is not secret.
    fn extensions(&mut self, root: &Table) -> Option<Extensions> {
        let Some(value) = root.get("extensions") else {
            return Some(Extensions::none());
        };
        let Some(table) = value.as_table() else {
            self.errors.push("extensions must be a table".to_owned());
            return None;
        };
        let mut entries = BTreeMap::new();
        for (name, value) in table {
            match extension(value) {
                Some(extension) => {
                    entries.insert(name.clone(), extension);
                }
                None => self.errors.push(format!(
                    "extensions.{name} must be a string, or a table of `text` or lowercase \
                     hexadecimal `hex`, and optionally `secret = true`"
                )),
            }
        }
        match Extensions::new(entries) {
            Ok(extensions) => Some(extensions),
            Err(error) => {
                self.errors.push(error.to_string());
                None
            }
        }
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
            let host = self.string(entry, &prefix, "host").and_then(|text| {
                let host = Host::parse(text);
                if host.is_none() {
                    self.errors.push(format!(
                        "{prefix}.host must be a dotted IPv4 address or bracketed canonical IPv6 address"
                    ));
                }
                host
            });
            if let Some(host) = host {
                dropspots.push(Dropspot { host });
            }
        }
        (dropspots.len() == entries.len()).then_some(dropspots)
    }

    fn community(&mut self, table: &Table) -> Option<Community> {
        let prefix = "community";
        let slots_per_dropspot = self.uint(table, prefix, "slots_per_dropspot");
        let slot_size_bytes = self.uint(table, prefix, "slot_size_bytes");
        let dropspots_written_per_round = self.uint(table, prefix, "dropspots_written_per_round");
        let dropspots_read_per_poll = self.uint(table, prefix, "dropspots_read_per_poll");
        let journal_entries = self.uint(table, prefix, "journal_entries");
        let opened_journal_entries = self.uint(table, prefix, "opened_journal_entries");
        let window_rounds = self.uint(table, prefix, "window_rounds");
        let round_period_ms = self.uint(table, prefix, "round_period_ms");
        let knock_lifetime_ms = self.uint(table, prefix, "knock_lifetime_ms");
        let dial_address_limit = self.narrow(table, prefix, "dial_address_limit");
        let request_deadline_ms = self.uint(table, prefix, "request_deadline_ms");
        let well_known_port = self.narrow(table, prefix, "well_known_port");
        let write_path = self.string(table, prefix, "write_path").map(str::to_owned);
        let read_path = self.string(table, prefix, "read_path").map(str::to_owned);
        let quorum = self.quorum(table, "quorum");
        let round_quorum = self.quorum(table, "round_quorum");

        Some(Community {
            slots_per_dropspot: slots_per_dropspot?,
            slot_size_bytes: slot_size_bytes?,
            dropspots_written_per_round: dropspots_written_per_round?,
            dropspots_read_per_poll: dropspots_read_per_poll?,
            journal_entries: journal_entries?,
            opened_journal_entries: opened_journal_entries?,
            window_rounds: window_rounds?,
            round_period_ms: round_period_ms?,
            knock_lifetime_ms: knock_lifetime_ms?,
            dial_address_limit: dial_address_limit?,
            request_deadline_ms: request_deadline_ms?,
            well_known_port: well_known_port?,
            write_path: write_path?,
            read_path: read_path?,
            quorum: quorum?,
            round_quorum: round_quorum?,
        })
    }

    fn quorum(&mut self, community: &Table, key: &str) -> Option<Quorum> {
        let prefix = format!("community.{key}");
        let table = self.table(community, "community", key, &["numerator", "denominator"])?;
        let numerator = self.uint(table, &prefix, "numerator");
        let denominator = self.uint(table, &prefix, "denominator");
        Some(Quorum {
            numerator: numerator?,
            denominator: denominator?,
        })
    }

    fn lifecycle(&mut self, table: &Table) -> Option<Lifecycle> {
        let values = Lifecycle::NAMES.map(|name| self.uint(table, "lifecycle", name));
        Some(Lifecycle::from_ordered(
            values
                .into_iter()
                .collect::<Option<Vec<_>>>()?
                .try_into()
                .ok()?,
        ))
    }

    fn session(&mut self, table: &Table) -> Option<Session> {
        let values = Session::NAMES.map(|name| self.uint(table, "session", name));
        Some(Session::from_ordered(
            values
                .into_iter()
                .collect::<Option<Vec<_>>>()?
                .try_into()
                .ok()?,
        ))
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
}

/// One extension's source value, if it has one of the accepted forms.
fn extension(value: &Value) -> Option<Extension> {
    let (bytes, secret) = match value {
        Value::String(text) => (text.as_bytes().to_vec(), false),
        Value::Table(table) => {
            let secret = match table.get("secret") {
                None => false,
                Some(secret) => secret.as_bool()?,
            };
            if table
                .keys()
                .any(|key| !matches!(key.as_str(), "text" | "hex" | "secret"))
            {
                return None;
            }
            let bytes = match (table.get("text"), table.get("hex")) {
                (Some(text), None) => text.as_str()?.as_bytes().to_vec(),
                (None, Some(hex)) => encoding::parse_hex(hex.as_str()?.as_bytes())?.to_vec(),
                _ => return None,
            };
            (bytes, secret)
        }
        _ => return None,
    };
    Some(match secret {
        false => Extension::new(bytes),
        true => Extension::secret(bytes),
    })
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

    fn example() -> Value {
        toml::from_str(EXAMPLE_SOURCE).unwrap()
    }

    #[test]
    fn a_minted_manifest_is_its_source_and_the_protocol_block() {
        let manifest = mint(&example()).unwrap();
        let reread: Value =
            toml::from_str(std::str::from_utf8(manifest.as_bytes()).unwrap()).unwrap();
        let errors = settings_from_source(&reread).unwrap_err();
        assert!(
            errors
                .iter()
                .all(|error| error == "protocol is not a manifest setting")
        );
    }

    #[test]
    fn unknown_source_settings_are_rejected() {
        let mut source = example();
        source["community"]
            .as_table_mut()
            .unwrap()
            .insert("slot_size".to_owned(), Value::Integer(4096));
        let errors = settings_from_source(&source).unwrap_err();
        assert!(
            errors
                .iter()
                .any(|error| error == "community.slot_size is not a manifest setting")
        );
    }

    #[test]
    fn source_extensions_are_text_or_hex_and_may_be_secret() {
        let source: Value = toml::from_str(
            "[extensions]\nb = \"text\"\na = { hex = \"00ff\" }\n\
             c = { text = \"hush\", secret = true }\nd = { hex = \"01\", secret = false }\n",
        )
        .unwrap();
        let extensions = extensions_from_source(&source).unwrap();
        let value = |name| extensions.get(name).map(Extension::value);
        assert_eq!(value("a"), Some(&[0x00, 0xff][..]));
        assert_eq!(value("b"), Some(&b"text"[..]));
        assert_eq!(value("c"), Some(&b"hush"[..]));
        let secret: Vec<_> = (extensions.iter())
            .filter(|(_, extension)| extension.is_secret())
            .map(|(name, _)| name)
            .collect();
        assert_eq!(secret, ["c"]);

        // A community's extensions read the same way, secret ones included.
        let mut community = example();
        let table = community.as_table_mut().unwrap();
        table.insert("extensions".to_owned(), source["extensions"].clone());
        assert_eq!(mint(&community).unwrap().extensions(), &extensions);

        for (bad, expected) in [
            ("[extensions]\nA = \"x\"\n", "extension name \"A\""),
            ("[extensions]\na = 1\n", "extensions.a must be a string"),
            (
                "[extensions]\na = { hex = \"0\" }\n",
                "extensions.a must be a string",
            ),
            (
                "[extensions]\na = { text = \"x\", hex = \"00\" }\n",
                "extensions.a must be",
            ),
            (
                "[extensions]\na = { secret = true }\n",
                "extensions.a must be",
            ),
            (
                "[extensions]\na = { text = \"x\", secret = 1 }\n",
                "extensions.a must be",
            ),
            (
                "[extensions]\na = { text = \"x\", other = 1 }\n",
                "extensions.a must be",
            ),
            ("extensions = 1\n", "extensions must be a table"),
            ("[other]\n", "other is not a group extension source table"),
        ] {
            let errors = extensions_from_source(&toml::from_str(bad).unwrap()).unwrap_err();
            assert!(
                errors.iter().any(|error| error.contains(expected)),
                "{bad}: {errors:?}"
            );
        }
    }

    #[test]
    fn constraint_violations_come_from_the_manifest() {
        let mut source = example();
        source["community"]["quorum"]["numerator"] = Value::Integer(5);
        let errors = mint(&source).unwrap_err();
        assert!(
            errors
                .iter()
                .any(|error| error == "the quorum numerator must be at most its denominator")
        );
    }
}
