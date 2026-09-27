//! Lexical forms from the manifest grammar, shared by parsing and constraint checks.

use alloc::{format, string::ToString};
use core::net::{Ipv4Addr, Ipv6Addr};

use super::{Host, Version};

pub(super) const MAX_UINT: u64 = i64::MAX as u64;

/// `uint`: no sign, no leading zeros, at most 2^63 - 1.
pub(super) fn uint(text: &str) -> Option<u64> {
    let canonical = text == "0" || (text.len() <= 19 && decimal_without_leading_zero(text));
    canonical
        .then(|| text.parse::<u64>().ok())
        .flatten()
        .filter(|value| *value <= MAX_UINT)
}

pub(super) fn boolean(text: &str) -> Option<bool> {
    match text {
        "true" => Some(true),
        "false" => Some(false),
        _ => None,
    }
}

/// `DQUOTE content DQUOTE`, where content holds no quote.
pub(super) fn quoted(text: &str) -> Option<&str> {
    text.strip_prefix('"')
        .and_then(|rest| rest.strip_suffix('"'))
        .filter(|content| !content.contains('"'))
}

pub(super) fn version(text: &str) -> Option<Version> {
    let mut numbers = text.split('.').map(|number| {
        (number == "0" || decimal_without_leading_zero(number))
            .then(|| number.parse::<u64>().ok())
            .flatten()
    });
    let version = Version {
        major: numbers.next()??,
        minor: numbers.next()??,
        patch: numbers.next()??,
    };
    numbers.next().is_none().then_some(version)
}

/// `identifier`: 1..63 lowercase letters, digits, or hyphens, starting and ending alphanumeric.
pub(super) fn identifier(text: &str) -> bool {
    let bytes = text.as_bytes();
    (1..=63).contains(&bytes.len())
        && bytes.first().is_some_and(|byte| lower_alnum(*byte))
        && bytes.last().is_some_and(|byte| lower_alnum(*byte))
        && bytes.iter().all(|byte| lower_alnum(*byte) || *byte == b'-')
}

/// `dns-name`, at most 253 bytes, with a letter in its final label.
pub(super) fn dns_name(text: &str) -> bool {
    text.len() <= 253
        && text.split('.').all(identifier)
        && text
            .rsplit('.')
            .next()
            .is_some_and(|label| label.bytes().any(|byte| byte.is_ascii_lowercase()))
}

/// `host`: a DNS name, a dotted IPv4 address, or a bracketed RFC 5952 IPv6 address.
pub(super) fn host(text: &str) -> Option<Host> {
    if let Some(inner) = text
        .strip_prefix('[')
        .and_then(|rest| rest.strip_suffix(']'))
    {
        let address: Ipv6Addr = inner.parse().ok()?;
        return (format!("{address}") == inner).then_some(Host::Ipv6(address));
    }
    if let Ok(address) = text.parse::<Ipv4Addr>() {
        return (format!("{address}") == text).then_some(Host::Ipv4(address));
    }
    dns_name(text).then(|| Host::Dns(text.to_string()))
}

/// `dropspot-path` holding exactly one `{index}` segment.
pub(super) fn dropspot_path(text: &str) -> bool {
    let Some(rest) = text.strip_prefix('/') else {
        return false;
    };
    let mut index_segments = 0;
    let segments_valid = rest.split('/').all(|segment| {
        if segment == "{index}" {
            index_segments += 1;
            return true;
        }
        let bytes = segment.as_bytes();
        bytes.first().is_some_and(|byte| lower_alnum(*byte))
            && bytes
                .iter()
                .all(|byte| lower_alnum(*byte) || matches!(byte, b'-' | b'.' | b'_'))
    });
    segments_valid && index_segments == 1
}

fn lower_alnum(byte: u8) -> bool {
    byte.is_ascii_lowercase() || byte.is_ascii_digit()
}

fn decimal_without_leading_zero(text: &str) -> bool {
    let bytes = text.as_bytes();
    bytes
        .first()
        .is_some_and(|byte| (b'1'..=b'9').contains(byte))
        && bytes.iter().all(u8::is_ascii_digit)
}
