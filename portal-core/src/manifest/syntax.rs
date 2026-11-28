// SPDX-License-Identifier: BUSL-1.1
//! Lexical forms from the manifest grammar, shared by parsing and constraint checks.

use alloc::format;
use core::net::{Ipv4Addr, Ipv6Addr};

use super::{Host, Version};

/// `uint`.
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

/// `URI` from RFC 3986, with IPv6 in its RFC 5952 form.
pub(super) fn uri(text: &str) -> bool {
    let Some((scheme, rest)) = text.split_once(':') else {
        return false;
    };
    let (rest, fragment) = rest.split_once('#').unwrap_or((rest, ""));
    let (hier_part, query) = rest.split_once('?').unwrap_or((rest, ""));
    let path_or_query = |byte| pchar(byte) || matches!(byte, b'/' | b'?');
    scheme
        .as_bytes()
        .first()
        .is_some_and(u8::is_ascii_alphabetic)
        && scheme
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'+' | b'-' | b'.'))
        && uri_hier_part(hier_part)
        && encoded(query, path_or_query)
        && encoded(fragment, path_or_query)
}

/// `hier-part`: an authority and `path-abempty`, or a path with no authority.
fn uri_hier_part(hier_part: &str) -> bool {
    let path = |byte| pchar(byte) || byte == b'/';
    match hier_part.strip_prefix("//") {
        Some(rest) => {
            let end = rest.find('/').unwrap_or(rest.len());
            uri_authority(&rest[..end]) && encoded(&rest[end..], path)
        }
        None => encoded(hier_part, path),
    }
}

/// `authority = [ userinfo "@" ] host [ ":" port ]`.
fn uri_authority(authority: &str) -> bool {
    let (userinfo, host_port) = match authority.split_once('@') {
        Some((userinfo, host_port)) => (userinfo, host_port),
        None => ("", authority),
    };
    let (host_ok, port) = match host_port.strip_prefix('[') {
        Some(rest) => {
            let Some((literal, after)) = rest.split_once(']') else {
                return false;
            };
            let port = match after.strip_prefix(':') {
                Some(port) => port,
                None if after.is_empty() => "",
                None => return false,
            };
            (ip_literal(literal), port)
        }
        None => {
            let (host, port) = host_port.split_once(':').unwrap_or((host_port, ""));
            (
                encoded(host, |byte| unreserved(byte) || sub_delim(byte)),
                port,
            )
        }
    };
    encoded(userinfo, |byte| {
        unreserved(byte) || sub_delim(byte) || byte == b':'
    }) && host_ok
        && port.bytes().all(|byte| byte.is_ascii_digit())
}

/// `IPv6address / IPvFuture`, the inside of an `IP-literal`.
fn ip_literal(literal: &str) -> bool {
    match literal.strip_prefix(['v', 'V']) {
        Some(future) => future.split_once('.').is_some_and(|(version, address)| {
            !version.is_empty()
                && version.bytes().all(|byte| byte.is_ascii_hexdigit())
                && !address.is_empty()
                && address
                    .bytes()
                    .all(|byte| unreserved(byte) || sub_delim(byte) || byte == b':')
        }),
        None => ipv6(literal).is_some(),
    }
}

/// `IPv6address` in its RFC 5952 form.
fn ipv6(text: &str) -> Option<Ipv6Addr> {
    let address: Ipv6Addr = text.parse().ok()?;
    (format!("{address}") == text).then_some(address)
}

/// Every byte is allowed or starts a `pct-encoded` triplet.
fn encoded(text: &str, allowed: impl Fn(u8) -> bool) -> bool {
    let bytes = text.as_bytes();
    let mut index = 0;
    while let Some(&byte) = bytes.get(index) {
        if byte == b'%' {
            let hex = bytes.get(index + 1..index + 3);
            if !hex.is_some_and(|hex| hex.iter().all(u8::is_ascii_hexdigit)) {
                return false;
            }
            index += 3;
        } else if allowed(byte) {
            index += 1;
        } else {
            return false;
        }
    }
    true
}

fn pchar(byte: u8) -> bool {
    unreserved(byte) || sub_delim(byte) || matches!(byte, b':' | b'@')
}

fn unreserved(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~')
}

fn sub_delim(byte: u8) -> bool {
    matches!(
        byte,
        b'!' | b'$' | b'&' | b'\'' | b'(' | b')' | b'*' | b'+' | b',' | b';' | b'='
    )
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

/// `host`, with IPv6 in its RFC 5952 form.
pub(super) fn host(text: &str) -> Option<Host> {
    if let Some(inner) = text
        .strip_prefix('[')
        .and_then(|rest| rest.strip_suffix(']'))
    {
        return ipv6(inner).map(Host::Ipv6);
    }
    let address: Ipv4Addr = text.parse().ok()?;
    (format!("{address}") == text).then_some(Host::Ipv4(address))
}

/// `dropspot-path`.
pub(super) fn dropspot_path(text: &str) -> bool {
    let Some(rest) = text.strip_prefix('/') else {
        return false;
    };
    rest.split('/').all(|segment| {
        let bytes = segment.as_bytes();
        bytes.first().is_some_and(|byte| lower_alnum(*byte))
            && bytes
                .iter()
                .all(|byte| lower_alnum(*byte) || matches!(byte, b'-' | b'.' | b'_'))
    })
}

fn lower_alnum(byte: u8) -> bool {
    byte.is_ascii_lowercase() || byte.is_ascii_digit()
}
