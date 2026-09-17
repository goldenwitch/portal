#![forbid(unsafe_code)]

use std::{
    fs, io,
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

mod contract;

pub use contract::{ContractManifest, ContractRole, ContractTransition};

pub const COMPOSITION_FORMAT: &str = "portal-composition-v1";
const COMPOSITION_NAME: &str = "composition.json";
const COMPOSITION_HASH_NAME: &str = "composition.sha256";

#[derive(Debug)]
pub enum CompositionError {
    Io(io::Error),
    Json(serde_json::Error),
    Invalid(String),
    Entropy(String),
}

impl std::fmt::Display for CompositionError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(error) => write!(formatter, "I/O error: {error}"),
            Self::Json(error) => write!(formatter, "composition JSON error: {error}"),
            Self::Invalid(message) => formatter.write_str(message),
            Self::Entropy(message) => {
                write!(formatter, "could not compose an identifier: {message}")
            }
        }
    }
}

impl std::error::Error for CompositionError {}

impl From<io::Error> for CompositionError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

impl From<serde_json::Error> for CompositionError {
    fn from(error: serde_json::Error) -> Self {
        Self::Json(error)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ProtocolManifest {
    pub identifier: String,
    pub version: String,
    pub encoding: String,
}

impl Default for ProtocolManifest {
    fn default() -> Self {
        Self {
            identifier: "portal.rescue".to_owned(),
            version: "1".to_owned(),
            encoding: "grpc".to_owned(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct BoardServerManifest {
    pub id: String,
    pub address: String,
    pub server_name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub enum RedundancyStrategy {
    #[serde(rename = "full-packet-replication-v1")]
    FullPacketReplicationV1,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RedundancyManifest {
    pub strategy: RedundancyStrategy,
    pub replicas: usize,
    pub quorum: usize,
}

impl Default for RedundancyManifest {
    fn default() -> Self {
        Self {
            strategy: RedundancyStrategy::FullPacketReplicationV1,
            replicas: portal::BOARD_ENDPOINT_COUNT,
            quorum: 3,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct BoardPolicyManifest {
    pub confirmations: usize,
    pub redundancy: RedundancyManifest,
}

impl Default for BoardPolicyManifest {
    fn default() -> Self {
        Self {
            confirmations: 3,
            redundancy: RedundancyManifest::default(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct BoardManifest {
    pub profile: String,
    pub servers: Vec<BoardServerManifest>,
    pub policy: BoardPolicyManifest,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ChannelManifest {
    pub id: String,
    pub domain: String,
}

impl ChannelManifest {
    pub fn default_minted() -> Self {
        Self {
            id: "portal-target".to_owned(),
            domain: "portal.wake.v1".to_owned(),
        }
    }

    pub fn channel(
        &self,
        entropy_hex: &str,
        contract_digest: &[u8],
        confirmations: usize,
    ) -> Result<portal::PortalChannel, CompositionError> {
        let entropy = decode_hex(entropy_hex)?;
        portal::PortalChannel::from_contract(
            self.id.clone(),
            self.domain.clone(),
            entropy,
            contract_digest,
            confirmations,
        )
        .map_err(|error| CompositionError::Invalid(error.to_string()))
    }
}

impl Default for BoardManifest {
    fn default() -> Self {
        Self {
            profile: "standard-v1".to_owned(),
            servers: (0..portal::BOARD_ENDPOINT_COUNT)
                .map(|index| BoardServerManifest {
                    id: format!("board-{index:02}"),
                    address: "127.0.0.1:4646".to_owned(),
                    server_name: "localhost".to_owned(),
                })
                .collect(),
            policy: BoardPolicyManifest::default(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ExecutionEntryPoint {
    pub name: String,
    pub kind: String,
    pub target: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PortalComposition {
    pub format: String,
    pub composition_id: String,
    pub portal_entropy_hex: String,
    pub contract: ContractManifest,
    pub protocol: ProtocolManifest,
    pub board: BoardManifest,
    pub policy: BoardPolicyManifest,
    pub channel: ChannelManifest,
    pub entrypoints: Vec<ExecutionEntryPoint>,
}

/// The verified composition is the Portal manifest carried by every entry point.
pub type PortalManifest = PortalComposition;

impl PortalComposition {
    pub fn contract_digest(&self) -> Result<[u8; 32], CompositionError> {
        self.contract.digest()
    }

    pub fn canonical_bytes(&self) -> Result<Vec<u8>, CompositionError> {
        let mut bytes = serde_json::to_vec_pretty(self)?;
        bytes.push(b'\n');
        Ok(bytes)
    }

    pub fn validate(&self) -> Result<(), CompositionError> {
        if self.format != COMPOSITION_FORMAT {
            return Err(CompositionError::Invalid(format!(
                "unsupported composition format: {}",
                self.format
            )));
        }
        validate_token("composition_id", &self.composition_id)?;
        self.contract.validate()?;
        let entropy = decode_hex(&self.portal_entropy_hex)?;
        if entropy.len() != portal::PORTAL_CHANNEL_KEY_LENGTH {
            return Err(CompositionError::Invalid(
                "portal entropy must contain 32 bytes".to_owned(),
            ));
        }
        portal::ProtocolHint::new(
            self.protocol.identifier.clone(),
            self.protocol.version.clone(),
            self.protocol.encoding.clone(),
        )
        .map_err(|error| CompositionError::Invalid(error.to_string()))?;
        if self.board.profile != "standard-v1" {
            return Err(CompositionError::Invalid(format!(
                "unsupported board profile: {}",
                self.board.profile
            )));
        }
        validate_policy("portal policy", &self.policy)?;
        validate_policy("board policy", &self.board.policy)?;
        if self.board.policy != self.policy {
            return Err(CompositionError::Invalid(
                "portal and board policies must match".to_owned(),
            ));
        }
        if self.board.servers.len() != portal::BOARD_ENDPOINT_COUNT {
            return Err(CompositionError::Invalid(format!(
                "board profile has {} known servers, expected {}",
                self.board.servers.len(),
                portal::BOARD_ENDPOINT_COUNT
            )));
        }
        if self.board.servers.len() != self.policy.redundancy.replicas {
            return Err(CompositionError::Invalid(
                "board replica count must match the board server count".to_owned(),
            ));
        }
        for (index, server) in self.board.servers.iter().enumerate() {
            validate_token("board server id", &server.id)?;
            validate_token("board server address", &server.address)?;
            validate_token("board server name", &server.server_name)?;
            if self.board.servers[..index]
                .iter()
                .any(|existing| existing.id == server.id)
            {
                return Err(CompositionError::Invalid(format!(
                    "duplicate board server id: {}",
                    server.id
                )));
            }
        }
        self.channel.channel(
            &self.portal_entropy_hex,
            &self.contract_digest()?,
            self.policy.confirmations,
        )?;
        if self.entrypoints.is_empty() {
            return Err(CompositionError::Invalid(
                "a Portal composition needs at least one execution entry point".to_owned(),
            ));
        }
        for (index, entrypoint) in self.entrypoints.iter().enumerate() {
            validate_token("entry point name", &entrypoint.name)?;
            validate_token("entry point kind", &entrypoint.kind)?;
            validate_token("entry point target", &entrypoint.target)?;
            if self.entrypoints[..index]
                .iter()
                .any(|existing| existing.name == entrypoint.name)
            {
                return Err(CompositionError::Invalid(format!(
                    "duplicate execution entry point: {}",
                    entrypoint.name
                )));
            }
        }
        Ok(())
    }

    pub fn entrypoint(&self, name: &str) -> Result<&ExecutionEntryPoint, CompositionError> {
        self.entrypoints
            .iter()
            .find(|entrypoint| entrypoint.name == name)
            .ok_or_else(|| {
                CompositionError::Invalid(format!("unknown execution entry point: {name}"))
            })
    }
}

#[derive(Debug, Clone)]
pub struct MintOptions {
    pub output_directory: PathBuf,
    pub composition_id: Option<String>,
    pub portal_entropy_hex: Option<String>,
    pub contract: ContractManifest,
    pub protocol: ProtocolManifest,
    pub board: Option<BoardManifest>,
    pub policy: Option<BoardPolicyManifest>,
    pub channel: Option<ChannelManifest>,
    pub entrypoints: Vec<ExecutionEntryPoint>,
}

pub fn mint(options: &MintOptions) -> Result<PortalComposition, CompositionError> {
    if options.output_directory.exists() {
        return Err(CompositionError::Invalid(format!(
            "output directory already exists: {}",
            options.output_directory.display()
        )));
    }

    let composition_id = options.composition_id.clone().unwrap_or(compose_id()?);
    let portal_entropy_hex = options
        .portal_entropy_hex
        .clone()
        .unwrap_or(mint_entropy_hex()?);
    let policy = options.policy.clone().unwrap_or_default();
    let board = options.board.clone().unwrap_or_else(|| BoardManifest {
        policy: policy.clone(),
        ..BoardManifest::default()
    });
    let composition = PortalComposition {
        format: COMPOSITION_FORMAT.to_owned(),
        composition_id,
        portal_entropy_hex,
        contract: options.contract.clone(),
        protocol: options.protocol.clone(),
        board,
        policy,
        channel: match &options.channel {
            Some(channel) => channel.clone(),
            None => ChannelManifest::default_minted(),
        },
        entrypoints: options.entrypoints.clone(),
    };
    write_composition(&options.output_directory, &composition)?;
    Ok(composition)
}

fn validate_policy(name: &str, policy: &BoardPolicyManifest) -> Result<(), CompositionError> {
    if policy.confirmations == 0 {
        return Err(CompositionError::Invalid(format!(
            "{name} confirmations must be greater than zero"
        )));
    }
    if policy.redundancy.replicas == 0 || policy.redundancy.replicas > portal::BOARD_ENDPOINT_COUNT
    {
        return Err(CompositionError::Invalid(format!(
            "{name} replica count must be between 1 and {}",
            portal::BOARD_ENDPOINT_COUNT
        )));
    }
    if policy.redundancy.quorum == 0 || policy.redundancy.quorum > policy.redundancy.replicas {
        return Err(CompositionError::Invalid(format!(
            "{name} redundancy quorum must be between 1 and the replica count"
        )));
    }
    Ok(())
}

pub fn verify_composition(
    composition_directory: impl AsRef<Path>,
) -> Result<PortalComposition, CompositionError> {
    let composition_directory = composition_directory.as_ref();
    let composition_bytes = fs::read(composition_directory.join(COMPOSITION_NAME))?;
    let composition: PortalComposition = serde_json::from_slice(&composition_bytes)?;
    composition.validate()?;
    if composition_bytes != composition.canonical_bytes()? {
        return Err(CompositionError::Invalid(
            "composition is not in canonical form".to_owned(),
        ));
    }

    let recorded_hash = read_recorded_hash(&composition_directory.join(COMPOSITION_HASH_NAME))?;
    let actual_hash = sha256_bytes(&composition_bytes);
    if recorded_hash != actual_hash {
        return Err(CompositionError::Invalid(
            "composition.sha256 does not match composition.json".to_owned(),
        ));
    }
    Ok(composition)
}

fn write_composition(
    composition_directory: &Path,
    composition: &PortalComposition,
) -> Result<(), CompositionError> {
    composition.validate()?;
    let bytes = composition.canonical_bytes()?;
    fs::create_dir_all(composition_directory)?;
    fs::write(composition_directory.join(COMPOSITION_NAME), &bytes)?;
    fs::write(
        composition_directory.join(COMPOSITION_HASH_NAME),
        format!("{}  {COMPOSITION_NAME}\n", sha256_bytes(&bytes)),
    )?;
    Ok(())
}

fn validate_token(name: &str, value: &str) -> Result<(), CompositionError> {
    if value.is_empty() || value.chars().any(char::is_whitespace) {
        return Err(CompositionError::Invalid(format!(
            "{name} must be non-empty and whitespace-free"
        )));
    }
    Ok(())
}

fn read_recorded_hash(path: &Path) -> Result<String, CompositionError> {
    let value = fs::read_to_string(path)?;
    let hash = value
        .split_whitespace()
        .next()
        .ok_or_else(|| CompositionError::Invalid("composition.sha256 is empty".to_owned()))?;
    if hash.len() != 64 || !hash.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(CompositionError::Invalid(
            "composition.sha256 does not contain a SHA-256 digest".to_owned(),
        ));
    }
    Ok(hash.to_owned())
}

fn sha256_bytes(bytes: &[u8]) -> String {
    let mut digest = Sha256::new();
    digest.update(bytes);
    hex_digest(&digest.finalize())
}

fn hex_digest(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut output = String::with_capacity(bytes.len() * 2);
    for &byte in bytes {
        output.push(HEX[(byte >> 4) as usize] as char);
        output.push(HEX[(byte & 0x0f) as usize] as char);
    }
    output
}

fn hex_encode(bytes: &[u8]) -> String {
    hex_digest(bytes)
}

fn decode_hex(value: &str) -> Result<Vec<u8>, CompositionError> {
    if !value.len().is_multiple_of(2) {
        return Err(CompositionError::Invalid(
            "hex value has odd length".to_owned(),
        ));
    }
    value
        .as_bytes()
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| {
            let high = hex_digit(pair[0])?;
            let low = hex_digit(pair[1])?;
            Ok((high << 4) | low)
        })
        .collect()
}

fn hex_digit(byte: u8) -> Result<u8, CompositionError> {
    match byte {
        b'0'..=b'9' => Ok(byte - b'0'),
        b'a'..=b'f' => Ok(byte - b'a' + 10),
        b'A'..=b'F' => Ok(byte - b'A' + 10),
        _ => Err(CompositionError::Invalid(
            "hex value contains invalid digit".to_owned(),
        )),
    }
}

fn mint_entropy_hex() -> Result<String, CompositionError> {
    let mut entropy = [0u8; portal::PORTAL_CHANNEL_KEY_LENGTH];
    getrandom::fill(&mut entropy).map_err(|error| CompositionError::Entropy(error.to_string()))?;
    Ok(hex_encode(&entropy))
}

fn compose_id() -> Result<String, CompositionError> {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).map_err(|error| CompositionError::Entropy(error.to_string()))?;
    Ok(format!("composition-{}", hex_digest(&bytes)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entrypoints() -> Vec<ExecutionEntryPoint> {
        vec![
            ExecutionEntryPoint {
                name: "operator".to_owned(),
                kind: "operator".to_owned(),
                target: "x86_64-pc-windows-msvc".to_owned(),
            },
            ExecutionEntryPoint {
                name: "rescue".to_owned(),
                kind: "uefi-initramfs".to_owned(),
                target: "x86_64-unknown-linux-musl".to_owned(),
            },
        ]
    }

    #[test]
    fn compose_and_verify_round_trip_resolves_any_entrypoint() {
        let root =
            std::env::temp_dir().join(format!("portal-composition-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);

        let composition = mint(&MintOptions {
            output_directory: root.clone(),
            composition_id: Some("field-kit".to_owned()),
            portal_entropy_hex: Some("11".repeat(32)),
            contract: ContractManifest::remote_shell(),
            protocol: ProtocolManifest::default(),
            board: None,
            policy: None,
            channel: None,
            entrypoints: entrypoints(),
        })
        .unwrap();
        let verified = verify_composition(&root).unwrap();

        assert_eq!(verified, composition);
        assert_eq!(
            verified
                .channel
                .channel(
                    &verified.portal_entropy_hex,
                    &verified.contract_digest().unwrap(),
                    verified.policy.confirmations,
                )
                .unwrap()
                .id(),
            "portal-target"
        );
        assert_eq!(verified.policy.confirmations, 3);
        assert_eq!(verified.board.policy, verified.policy);
        assert_eq!(
            verified.policy.redundancy.replicas,
            portal::BOARD_ENDPOINT_COUNT
        );
        assert_eq!(verified.policy.redundancy.quorum, 3);
        assert_eq!(verified.entrypoint("operator").unwrap().kind, "operator");
        assert_eq!(
            verified.entrypoint("rescue").unwrap().target,
            "x86_64-unknown-linux-musl"
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn verification_rejects_a_tampered_composition_hash() {
        let root =
            std::env::temp_dir().join(format!("portal-composition-tamper-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        mint(&MintOptions {
            output_directory: root.clone(),
            composition_id: Some("field-kit".to_owned()),
            portal_entropy_hex: Some("22".repeat(32)),
            contract: ContractManifest::remote_shell(),
            protocol: ProtocolManifest::default(),
            board: None,
            policy: None,
            channel: None,
            entrypoints: entrypoints(),
        })
        .unwrap();
        fs::write(
            root.join(COMPOSITION_HASH_NAME),
            format!("{}  composition.json\n", "0".repeat(64)),
        )
        .unwrap();

        assert!(verify_composition(&root).is_err());
        fs::remove_dir_all(root).unwrap();
    }
}
