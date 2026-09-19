use bytes::{Buf, Bytes};
use h3::quic::RecvStream;
use http::{header::HeaderMap, Method, Request};

use super::{TunnelError, TunnelFailure};

pub const SESSION_NONCE_HEADER: &str = "portal-session-nonce";
pub const BOOTSTRAP_DIGEST_HEADER: &str = "portal-bootstrap-digest";
pub const SESSION_PROOF_HEADER: &str = "portal-session-proof";
pub const TIME_PATH: &str = "/portal.v2.Portal/Time";
pub const TIME_CONFIRM_PATH: &str = "/portal.v2.Portal/Time/Confirm";
pub const TIME_OPERATOR_SENT_HEADER: &str = "portal-time-operator-sent-ms";
pub const TIME_ENDPOINT_RECEIVED_HEADER: &str = "portal-time-endpoint-received-ms";
pub const TIME_ENDPOINT_SENT_HEADER: &str = "portal-time-endpoint-sent-ms";
pub const TIME_OPERATOR_RECEIVED_HEADER: &str = "portal-time-operator-received-ms";
pub const ACTION_ID_HEADER: &str = "portal-action-id";
pub const ACTION_SEQUENCE_HEADER: &str = "portal-action-sequence";
pub const ACTION_NOT_BEFORE_HEADER: &str = "portal-action-not-before-ms";
pub const ACTION_EXPIRES_HEADER: &str = "portal-action-expires-ms";
// tunnel.md §Time negotiation fixes 250 ms clock uncertainty and a 30 s agreement lifetime.
pub const DEFAULT_TIME_CLOCK_UNCERTAINTY_MILLIS: u64 = 250;
pub const DEFAULT_TIME_AGREEMENT_LIFETIME_MILLIS: u64 = 30_000;

pub(crate) const STAGE_ONE_HEADERS: &[&str] = &[
    SESSION_NONCE_HEADER,
    BOOTSTRAP_DIGEST_HEADER,
    SESSION_PROOF_HEADER,
    TIME_OPERATOR_SENT_HEADER,
];
pub(crate) const STAGE_TWO_HEADERS: &[&str] = &[
    TIME_ENDPOINT_RECEIVED_HEADER,
    TIME_ENDPOINT_SENT_HEADER,
    SESSION_PROOF_HEADER,
];
pub(crate) const STAGE_THREE_HEADERS: &[&str] = &[
    SESSION_PROOF_HEADER,
    TIME_OPERATOR_SENT_HEADER,
    TIME_ENDPOINT_RECEIVED_HEADER,
    TIME_ENDPOINT_SENT_HEADER,
    TIME_OPERATOR_RECEIVED_HEADER,
];
pub(crate) const STAGE_FOUR_HEADERS: &[&str] = &[SESSION_PROOF_HEADER];
pub(crate) const ACTION_HEADERS: &[&str] = &[
    SESSION_PROOF_HEADER,
    ACTION_ID_HEADER,
    ACTION_SEQUENCE_HEADER,
    ACTION_NOT_BEFORE_HEADER,
    ACTION_EXPIRES_HEADER,
];

pub(crate) fn require_request_shape(
    request: &Request<()>,
    path: &str,
    authority: &str,
) -> Result<(), TunnelError> {
    if request.method() != Method::POST
        || request.uri().path() != path
        || request.uri().query().is_some()
        || request.uri().authority().map(|value| value.as_str()) != Some(authority)
    {
        return Err(TunnelFailure::InvalidNegotiation.into());
    }
    Ok(())
}

pub(crate) fn require_exact_headers(
    headers: &HeaderMap,
    expected: &[&str],
) -> Result<(), TunnelError> {
    for name in expected {
        if headers.get_all(*name).iter().count() != 1 {
            return Err(if headers.get_all(*name).iter().count() > 1 {
                TunnelFailure::DuplicateHeader
            } else {
                TunnelFailure::InvalidHeader
            }
            .into());
        }
    }
    for name in headers.keys() {
        if name.as_str().starts_with("portal-")
            && !expected
                .iter()
                .any(|expected_name| *expected_name == name.as_str())
        {
            return Err(TunnelFailure::UnexpectedRequest.into());
        }
    }
    Ok(())
}

pub(crate) fn header_text(headers: &HeaderMap, name: &str) -> Result<String, TunnelError> {
    let value = headers
        .get(name)
        .ok_or(TunnelFailure::InvalidHeader)?
        .to_str()
        .map_err(|_| TunnelFailure::InvalidHeader)?;
    if value.is_empty() || value.contains(',') {
        return Err(TunnelFailure::InvalidHeader.into());
    }
    Ok(value.to_owned())
}

pub(crate) fn header_i64(headers: &HeaderMap, name: &str) -> Result<i64, TunnelError> {
    let value = header_text(headers, name)?;
    let parsed = value
        .parse::<i64>()
        .map_err(|_| TunnelFailure::InvalidHeader)?;
    if parsed.to_string() != value {
        return Err(TunnelFailure::InvalidHeader.into());
    }
    Ok(parsed)
}

pub(crate) fn header_u64(headers: &HeaderMap, name: &str) -> Result<u64, TunnelError> {
    let value = header_text(headers, name)?;
    let parsed = value
        .parse::<u64>()
        .map_err(|_| TunnelFailure::InvalidHeader)?;
    if parsed.to_string() != value {
        return Err(TunnelFailure::InvalidHeader.into());
    }
    Ok(parsed)
}

pub(crate) fn header_hex32(headers: &HeaderMap, name: &str) -> Result<[u8; 32], TunnelError> {
    decode_hex32(&header_text(headers, name)?)
}

pub(crate) fn decode_hex32(value: &str) -> Result<[u8; 32], TunnelError> {
    if value.len() != 64 || !value.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(TunnelFailure::InvalidHeader.into());
    }
    let mut output = [0u8; 32];
    for (index, pair) in value.as_bytes().as_chunks::<2>().0.iter().enumerate() {
        output[index] = (hex_value(pair[0]) << 4) | hex_value(pair[1]);
    }
    Ok(output)
}

pub(crate) fn hex_encode(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut output = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        output.push(HEX[(byte >> 4) as usize] as char);
        output.push(HEX[(byte & 0x0f) as usize] as char);
    }
    output
}

pub(crate) async fn require_empty_body<S>(
    stream: &mut h3::server::RequestStream<S, Bytes>,
) -> Result<(), TunnelError>
where
    S: RecvStream,
{
    while let Some(chunk) = stream.recv_data().await? {
        if !chunk.chunk().is_empty() {
            return Err(TunnelFailure::InvalidNegotiation.into());
        }
    }
    Ok(())
}

fn hex_value(byte: u8) -> u8 {
    match byte {
        b'0'..=b'9' => byte - b'0',
        b'a'..=b'f' => byte - b'a' + 10,
        b'A'..=b'F' => byte - b'A' + 10,
        _ => 0,
    }
}
