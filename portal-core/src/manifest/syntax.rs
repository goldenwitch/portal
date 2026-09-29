//! Lexical forms from the manifest grammar, shared by parsing and constraint checks.

use alloc::format;
use core::net::{Ipv4Addr, Ipv6Addr};

use super::{Host, Version};

/// `uint`: no sign, no leading zeros, at most 19 digits.
pub(super) fn uint(text: &str) -> Option<u64> {
    let bytes = text.as_bytes();
    let canonical = text == "0"
        || (bytes.len() <= 19
            && bytes
                .first()
                .is_some_and(|byte| (b'1'..=b'9').contains(byte))
            && bytes.iter().all(u8::is_ascii_digit));
    canonical.then(|| text.parse::<u64>().ok()).flatten()
}

/// `DQUOTE content DQUOTE`, where content holds no quote.
pub(super) fn quoted(text: &str) -> Option<&str> {
    text.strip_prefix('"')
        .and_then(|rest| rest.strip_suffix('"'))
        .filter(|content| !content.contains('"'))
}

/// `URI` from RFC 3986.
pub(super) fn uri(text: &str) -> bool {
    iri_string::types::UriStr::new(text).is_ok()
}

pub(super) fn version(text: &str) -> Option<Version> {
    let mut numbers = text.split('.').map(uint);
    let version = Version {
        major: numbers.next()??,
        minor: numbers.next()??,
        patch: numbers.next()??,
    };
    numbers.next().is_none().then_some(version)
}

/// `host`: a dotted IPv4 address or a bracketed RFC 5952 IPv6 address.
pub(super) fn host(text: &str) -> Option<Host> {
    if let Some(inner) = text
        .strip_prefix('[')
        .and_then(|rest| rest.strip_suffix(']'))
    {
        let address: Ipv6Addr = inner.parse().ok()?;
        return (format!("{address}") == inner).then_some(Host::Ipv6(address));
    }
    let address: Ipv4Addr = text.parse().ok()?;
    (format!("{address}") == text).then_some(Host::Ipv4(address))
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
