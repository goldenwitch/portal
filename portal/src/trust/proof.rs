use std::fmt;

use hmac::{Hmac, Mac};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;

use super::{
    encoding::{encode_v, Encoder, EncodingError, Parser},
    RendezvousBootstrap,
};

type HmacSha256 = Hmac<Sha256>;

// authentication.md §Exporter-bound authorization fixes stages 1..5 and their field widths.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum ProofStage {
    OperatorTimeRequest = 1,
    EndpointTimeResponse = 2,
    OperatorConfirmation = 3,
    EndpointConfirmationAcknowledgement = 4,
    OperatorAction = 5,
}

impl ProofStage {
    pub const fn as_u8(self) -> u8 {
        self as u8
    }

    fn from_u8(stage: u8) -> Result<Self, ProofError> {
        match stage {
            1 => Ok(Self::OperatorTimeRequest),
            2 => Ok(Self::EndpointTimeResponse),
            3 => Ok(Self::OperatorConfirmation),
            4 => Ok(Self::EndpointConfirmationAcknowledgement),
            5 => Ok(Self::OperatorAction),
            other => Err(ProofError::InvalidStage(other)),
        }
    }

    fn validate_fields(self, fields: &[u8]) -> Result<(), ProofError> {
        let expected = match self {
            Self::OperatorTimeRequest => 8,
            Self::EndpointTimeResponse => 24,
            Self::OperatorConfirmation | Self::EndpointConfirmationAcknowledgement => 32,
            Self::OperatorAction => return validate_stage5_fields(fields),
        };
        if fields.len() == expected {
            Ok(())
        } else {
            Err(ProofError::InvalidFields {
                stage: self.as_u8(),
                actual: fields.len(),
                expected,
            })
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProofError {
    Encoding(EncodingError),
    InvalidDigestLength {
        actual: usize,
    },
    InvalidKeyLength {
        actual: usize,
    },
    InvalidInputLength {
        actual: usize,
    },
    InvalidStage(u8),
    InvalidFields {
        stage: u8,
        actual: usize,
        expected: usize,
    },
    InvalidBootstrap,
    InvalidActionId,
}

impl fmt::Display for ProofError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Encoding(error) => error.fmt(formatter),
            Self::InvalidDigestLength { actual } => {
                write!(formatter, "identity digest has {actual} bytes; expected 32")
            }
            Self::InvalidKeyLength { actual } => {
                write!(formatter, "proof key has {actual} bytes; expected 32")
            }
            Self::InvalidInputLength { actual } => {
                write!(formatter, "proof input has {actual} bytes; expected 32")
            }
            Self::InvalidStage(stage) => write!(formatter, "unsupported proof stage {stage}"),
            Self::InvalidFields {
                stage,
                actual,
                expected,
            } => write!(
                formatter,
                "proof stage {stage} has {actual} field bytes; expected {expected}"
            ),
            Self::InvalidBootstrap => formatter.write_str("rendezvous bootstrap is invalid"),
            Self::InvalidActionId => formatter.write_str("action id is not a valid stage-5 value"),
        }
    }
}

impl std::error::Error for ProofError {}

impl From<EncodingError> for ProofError {
    fn from(error: EncodingError) -> Self {
        Self::Encoding(error)
    }
}

pub fn build_tunnel_context(
    bootstrap: &RendezvousBootstrap,
    channel_domain: &str,
    channel_id: &str,
    operator_identity_digest: &[u8],
    endpoint_identity_digest: &[u8],
) -> Result<Vec<u8>, ProofError> {
    validate_digest(operator_identity_digest)?;
    validate_digest(endpoint_identity_digest)?;
    validate_channel_text(channel_domain)?;
    validate_channel_text(channel_id)?;

    let bootstrap_digest = bootstrap.sha256().map_err(|error| match error {
        super::RendezvousBootstrapError::Encoding(error) => ProofError::Encoding(error),
        _ => ProofError::InvalidBootstrap,
    })?;
    let mut encoder = Encoder::new();
    encoder.push_text("portal.tunnel.context.v2")?;
    encoder.push_bytes(&bootstrap_digest);
    encoder.push_text(bootstrap.server_name().as_str())?;
    encoder.push_bytes(bootstrap.session_nonce());
    encoder.push_text(channel_domain)?;
    encoder.push_text(channel_id)?;
    encoder.push_bytes(operator_identity_digest);
    encoder.push_bytes(endpoint_identity_digest);
    encoder.push_text("operator")?;
    encoder.push_text("endpoint")?;
    Ok(encoder.finish())
}

pub fn build_context(
    bootstrap: &RendezvousBootstrap,
    channel_domain: &str,
    channel_id: &str,
    operator_identity_digest: &[u8],
    endpoint_identity_digest: &[u8],
) -> Result<Vec<u8>, ProofError> {
    build_tunnel_context(
        bootstrap,
        channel_domain,
        channel_id,
        operator_identity_digest,
        endpoint_identity_digest,
    )
}

pub fn stage1_fields(operator_sent_millis: i64) -> [u8; 8] {
    operator_sent_millis.to_be_bytes()
}

pub fn stage2_fields(
    operator_sent_millis: i64,
    endpoint_received_millis: i64,
    endpoint_sent_millis: i64,
) -> [u8; 24] {
    let mut fields = [0u8; 24];
    fields[..8].copy_from_slice(&operator_sent_millis.to_be_bytes());
    fields[8..16].copy_from_slice(&endpoint_received_millis.to_be_bytes());
    fields[16..].copy_from_slice(&endpoint_sent_millis.to_be_bytes());
    fields
}

pub fn stage3_fields(
    operator_sent_millis: i64,
    endpoint_received_millis: i64,
    endpoint_sent_millis: i64,
    operator_received_millis: i64,
) -> [u8; 32] {
    let mut fields = [0u8; 32];
    fields[..8].copy_from_slice(&operator_sent_millis.to_be_bytes());
    fields[8..16].copy_from_slice(&endpoint_received_millis.to_be_bytes());
    fields[16..24].copy_from_slice(&endpoint_sent_millis.to_be_bytes());
    fields[24..].copy_from_slice(&operator_received_millis.to_be_bytes());
    fields
}

pub fn stage4_fields(
    operator_sent_millis: i64,
    endpoint_received_millis: i64,
    endpoint_sent_millis: i64,
    operator_received_millis: i64,
) -> [u8; 32] {
    stage3_fields(
        operator_sent_millis,
        endpoint_received_millis,
        endpoint_sent_millis,
        operator_received_millis,
    )
}

pub fn stage5_fields(
    action_id: &str,
    sequence: u64,
    not_before_millis: i64,
    expires_millis: i64,
) -> Result<Vec<u8>, ProofError> {
    // authentication.md §Canonical encoding applies HTTP header-value controls to action IDs.
    if action_id.is_empty()
        || action_id.len() > 255
        || action_id
            .bytes()
            .any(|byte| byte < 0x20 || byte == 0x7f || byte == b'\r' || byte == b'\n')
    {
        return Err(ProofError::InvalidActionId);
    }
    let mut encoder = Encoder::new();
    encoder.push_text(action_id)?;
    encoder.push_u64(sequence);
    encoder.push_i64(not_before_millis);
    encoder.push_i64(expires_millis);
    Ok(encoder.finish())
}

pub fn exporter_bound_proof(
    channel_key: impl AsRef<[u8]>,
    exporter: impl AsRef<[u8]>,
    context: &[u8],
    stage: u8,
    fields: &[u8],
) -> Result<[u8; 32], ProofError> {
    let channel_key = channel_key.as_ref();
    let exporter = exporter.as_ref();
    if channel_key.len() != 32 {
        return Err(ProofError::InvalidKeyLength {
            actual: channel_key.len(),
        });
    }
    if exporter.len() != 32 {
        return Err(ProofError::InvalidInputLength {
            actual: exporter.len(),
        });
    }
    let stage = ProofStage::from_u8(stage)?;
    stage.validate_fields(fields)?;
    let context_digest = Sha256::digest(context);
    let encoded_fields = encode_v(fields)?;
    let mut mac = HmacSha256::new_from_slice(channel_key).expect("validated HMAC key length");
    mac.update(&encode_v(b"portal.tunnel.proof.v2")?);
    mac.update(exporter);
    mac.update(&context_digest);
    mac.update(&[stage.as_u8()]);
    mac.update(&encoded_fields);
    let digest = mac.finalize().into_bytes();
    let mut proof = [0u8; 32];
    proof.copy_from_slice(&digest);
    Ok(proof)
}

pub fn proof(
    channel_key: impl AsRef<[u8]>,
    exporter: impl AsRef<[u8]>,
    context: &[u8],
    stage: u8,
    fields: &[u8],
) -> Result<[u8; 32], ProofError> {
    exporter_bound_proof(channel_key, exporter, context, stage, fields)
}

pub fn constant_time_proof_eq(expected: &[u8], actual: &[u8]) -> bool {
    expected.len() == actual.len() && expected.ct_eq(actual).into()
}

pub fn verify_proof(expected: &[u8], actual: &[u8]) -> bool {
    constant_time_proof_eq(expected, actual)
}

fn validate_digest(digest: &[u8]) -> Result<(), ProofError> {
    if digest.len() == 32 {
        Ok(())
    } else {
        Err(ProofError::InvalidDigestLength {
            actual: digest.len(),
        })
    }
}

fn validate_channel_text(value: &str) -> Result<(), ProofError> {
    if value.is_empty() || value.len() > 255 {
        return Err(ProofError::Encoding(EncodingError::ValueTooLarge {
            actual: value.len(),
            maximum: 255,
        }));
    }
    Ok(())
}

fn validate_stage5_fields(fields: &[u8]) -> Result<(), ProofError> {
    let mut parser = Parser::new(fields);
    let action_id = parser
        .read_v_with_limit(255)
        .map_err(ProofError::Encoding)?;
    if action_id.is_empty()
        || action_id
            .iter()
            .any(|byte| *byte < 0x20 || *byte == 0x7f || *byte == b'\r' || *byte == b'\n')
        || std::str::from_utf8(action_id).is_err()
    {
        return Err(ProofError::InvalidActionId);
    }
    parser.read_u64().map_err(ProofError::Encoding)?;
    parser.read_i64().map_err(ProofError::Encoding)?;
    parser.read_i64().map_err(ProofError::Encoding)?;
    parser.finish().map_err(ProofError::Encoding)
}

#[cfg(test)]
mod tests {
    use std::net::SocketAddr;

    use super::*;

    fn hex(value: &str) -> Vec<u8> {
        value
            .as_bytes()
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| {
                let high = (pair[0] as char).to_digit(16).expect("hex") as u8;
                let low = (pair[1] as char).to_digit(16).expect("hex") as u8;
                (high << 4) | low
            })
            .collect()
    }

    #[test]
    fn context_and_stage_one_match_the_contract_vector() {
        let bootstrap = RendezvousBootstrap::new(
            "127.0.0.1:4545".parse::<SocketAddr>().expect("address"),
            "endpoint.test",
            [0x44; 32],
        )
        .expect("bootstrap");
        let context =
            build_tunnel_context(&bootstrap, "portal.test", "audit", &[0x22; 32], &[0x33; 32])
                .expect("context");
        assert_eq!(context.len(), 221);
        assert_eq!(
            Sha256::digest(&context).as_slice(),
            hex("eb79cbda90250bc1d55567b0c51311907183b9cf01bbc8f41c35bb2b2b02c5d4")
        );

        let fields = stage1_fields(1_000);
        assert_eq!(fields, hex("00000000000003e8").as_slice());
        let proof =
            exporter_bound_proof([0x11; 32], [0x55; 32], &context, 1, &fields).expect("proof");
        assert_eq!(
            proof,
            hex("a5bb67e6fbe2b3a94ab1dac03a4bbd43b8fe9929d8d6fe2530a3027a5b0c48d7").as_slice()
        );
    }

    #[test]
    fn proof_comparison_is_constant_time_for_fixed_length_values() {
        let expected = [0x11; 32];
        assert!(constant_time_proof_eq(&expected, &[0x11; 32]));
        assert!(!constant_time_proof_eq(&expected, &[0x12; 32]));
        assert!(!constant_time_proof_eq(&expected, &[0x11; 31]));
    }
}
