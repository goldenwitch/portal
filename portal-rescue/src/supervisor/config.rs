use std::{collections::HashMap, error::Error, fs, io, net::SocketAddr, path::Path};

pub const CONFIG_PATH: &str = "/portal/rescue.conf";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    BootProof,
    SessionProof,
    Production,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    pub listen: String,
    pub announce: Option<String>,
    pub board_certificate_present: bool,
    pub mode: Mode,
    pub reboot_proof_only: bool,
    pub target_recovery: bool,
    pub network_wait_seconds: u64,
    pub accept_wait_seconds: u64,
}

impl Config {
    pub fn load(path: &Path) -> Result<Self, Box<dyn Error + Send + Sync>> {
        let values = parse_config(fs::read_to_string(path)?);
        let listen = required_value(&values, "PORTAL_RESCUE_LISTEN")?;
        listen.parse::<SocketAddr>().map_err(|error| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                format!("invalid rescue listen address {listen}: {error}"),
            )
        })?;
        let boot_proof_only = is_enabled(&values, "PORTAL_BOOT_PROOF_ONLY");
        let session_proof_only = is_enabled(&values, "PORTAL_SESSION_PROOF_ONLY");
        let mode = match (boot_proof_only, session_proof_only) {
            (true, false) => Mode::BootProof,
            (false, true) => Mode::SessionProof,
            (false, false) => Mode::Production,
            (true, true) => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "boot and session proof modes cannot both be enabled",
                )
                .into());
            }
        };
        Ok(Self {
            listen,
            announce: optional_value(&values, "PORTAL_RESCUE_ANNOUNCE"),
            board_certificate_present: is_enabled(&values, "PORTAL_BOARD_CERTIFICATE_PRESENT"),
            mode,
            reboot_proof_only: is_enabled(&values, "PORTAL_REBOOT_PROOF_ONLY"),
            target_recovery: is_enabled(&values, "PORTAL_TARGET_RECOVERY"),
            network_wait_seconds: positive_seconds(&values, "PORTAL_NETWORK_WAIT_SECONDS", 120),
            accept_wait_seconds: positive_seconds(&values, "PORTAL_RESCUE_ACCEPT_WAIT_SECONDS", 60),
        })
    }
}

fn parse_config(contents: String) -> HashMap<String, String> {
    let mut values = HashMap::new();
    for line in contents.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let line = line.strip_prefix("export ").unwrap_or(line);
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let value = value
            .trim()
            .trim_matches(|character| character == '\'' || character == '"');
        values.insert(key.trim().to_owned(), value.to_owned());
    }
    values
}

fn required_value(
    values: &HashMap<String, String>,
    key: &str,
) -> Result<String, Box<dyn Error + Send + Sync>> {
    optional_value(values, key).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!("missing rescue config: {key}"),
        )
        .into()
    })
}

fn optional_value(values: &HashMap<String, String>, key: &str) -> Option<String> {
    values.get(key).cloned().filter(|value| !value.is_empty())
}

fn is_enabled(values: &HashMap<String, String>, key: &str) -> bool {
    values.get(key).is_some_and(|value| value == "1")
}

fn positive_seconds(values: &HashMap<String, String>, key: &str, default: u64) -> u64 {
    values
        .get(key)
        .and_then(|value| value.parse::<u64>().ok())
        .filter(|value| *value > 0)
        .unwrap_or(default)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_exported_quoted_values() {
        let values = parse_config("export FOO='bar'\nBAZ=\"qux\"\n".to_owned());
        assert_eq!(values.get("FOO"), Some(&"bar".to_owned()));
        assert_eq!(values.get("BAZ"), Some(&"qux".to_owned()));
    }

    #[test]
    fn invalid_waits_use_finite_defaults() {
        let values = parse_config("WAIT=0\n".to_owned());
        assert_eq!(positive_seconds(&values, "WAIT", 120), 120);
        let values = parse_config("WAIT=nope\n".to_owned());
        assert_eq!(positive_seconds(&values, "WAIT", 120), 120);
    }

    #[test]
    fn proof_modes_are_mutually_exclusive() {
        let path = std::env::temp_dir().join("portal-rescue-supervisor-config-test");
        fs::write(
            &path,
            "PORTAL_RESCUE_LISTEN='0.0.0.0:4545'\nPORTAL_BOOT_PROOF_ONLY=1\nPORTAL_SESSION_PROOF_ONLY=1\n",
        )
        .expect("write config");
        let error = Config::load(&path).expect_err("both proof modes must fail");
        assert!(error.to_string().contains("cannot both be enabled"));
        let _ = fs::remove_file(path);
    }
}
