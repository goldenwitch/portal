use portal::{ProtocolHint, ProtocolHintError, ProtocolProfile};
use prost::Message;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PingError {
    InvalidFrame,
    InvalidMessage,
}

#[derive(Clone, PartialEq, Message)]
pub struct PingRequest {
    #[prost(string, tag = "1")]
    message: String,
}

impl PingRequest {
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }

    pub fn message(&self) -> &str {
        &self.message
    }

    pub fn encode_grpc_frame(&self) -> Vec<u8> {
        encode_grpc_frame(self)
    }

    pub fn decode_grpc_frame(frame: &[u8]) -> Result<Self, PingError> {
        decode_grpc_frame(frame)
    }
}

#[derive(Clone, PartialEq, Message)]
pub struct PingResponse {
    #[prost(string, tag = "1")]
    message: String,
}

impl PingResponse {
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }

    pub fn message(&self) -> &str {
        &self.message
    }

    pub fn encode_grpc_frame(&self) -> Vec<u8> {
        encode_grpc_frame(self)
    }

    pub fn decode_grpc_frame(frame: &[u8]) -> Result<Self, PingError> {
        decode_grpc_frame(frame)
    }
}

pub struct PingProfile {
    hint: ProtocolHint,
}

impl PingProfile {
    pub fn new() -> Result<Self, ProtocolHintError> {
        Ok(Self {
            hint: ProtocolHint::new("portal.ping", "1", "grpc")?,
        })
    }
}

impl ProtocolProfile for PingProfile {
    fn hint(&self) -> &ProtocolHint {
        &self.hint
    }
}

fn encode_grpc_frame<M: Message>(message: &M) -> Vec<u8> {
    let encoded = message.encode_to_vec();
    let mut frame = Vec::with_capacity(5 + encoded.len());
    frame.push(0);
    frame.extend_from_slice(&(encoded.len() as u32).to_be_bytes());
    frame.extend_from_slice(&encoded);
    frame
}

fn decode_grpc_frame<M: Message + Default>(frame: &[u8]) -> Result<M, PingError> {
    if frame.len() < 5 || frame[0] != 0 {
        return Err(PingError::InvalidFrame);
    }
    let length = u32::from_be_bytes(
        frame[1..5]
            .try_into()
            .map_err(|_| PingError::InvalidFrame)?,
    ) as usize;
    if frame.len() != length + 5 {
        return Err(PingError::InvalidFrame);
    }
    M::decode(&frame[5..]).map_err(|_| PingError::InvalidMessage)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ping_profile_owns_message_framing_and_hint() {
        let profile = PingProfile::new().unwrap();
        let request = PingRequest::new("hello");
        let decoded = PingRequest::decode_grpc_frame(&request.encode_grpc_frame()).unwrap();

        assert_eq!(decoded.message(), "hello");
        assert_eq!(profile.hint().identifier(), "portal.ping");
        assert_eq!(profile.hint().version(), "1");
        assert_eq!(profile.hint().encoding(), "grpc");
    }
}
