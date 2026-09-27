//! Reads manifest bytes by the grammar in `spec/manifest.md`, line by line.

use alloc::{
    format,
    string::{String, ToString},
    vec::Vec,
};

use super::{
    syntax, Bound, Community, Dropspot, LocalBounds, ManifestError, ManifestSettings, Quorum,
    MAX_DROPSPOTS, PROTOCOL_BLOCK,
};

pub(super) fn parse(bytes: &[u8]) -> Result<ManifestSettings, ManifestError> {
    let text = core::str::from_utf8(bytes)
        .ok()
        .filter(|text| text.is_ascii())
        .ok_or_else(|| syntax_error(1, "ASCII text"))?;
    // Only empty input lacks the final LF, which the canonical form supplies otherwise.
    let body = text.strip_suffix('\n').unwrap_or(text);
    let mut lines = Lines {
        lines: body.split('\n').collect(),
        next: 0,
    };

    lines.expect("[manifest]")?;
    let version = lines.value("version", "a version such as 1.0.0", |raw| {
        syntax::quoted(raw).and_then(syntax::version)
    })?;

    let mut dropspots = Vec::new();
    loop {
        lines.expect("")?;
        if lines.peek() != Some("[[dropspots]]") {
            break;
        }
        if dropspots.len() == MAX_DROPSPOTS {
            return Err(lines.error("at most 65536 Dropspots"));
        }
        lines.advance();
        dropspots.push(dropspot(&mut lines)?);
    }
    if dropspots.is_empty() {
        return Err(lines.error("[[dropspots]]"));
    }

    lines.expect("[community]")?;
    let slots_per_dropspot = lines.uint("slots_per_dropspot")?;
    let slot_size_bytes = lines.uint("slot_size_bytes")?;
    let required_contiguous_rounds = lines.uint("required_contiguous_rounds")?;
    let round_period_ms = lines.uint("round_period_ms")?;
    let round_gap_limit_ms = lines.uint("round_gap_limit_ms")?;
    let mean_poll_interval_ms = lines.uint("mean_poll_interval_ms")?;
    let dial_address_limit = lines.value("dial_address_limit", "an integer in 0..255", |raw| {
        syntax::uint(raw).and_then(|value| u8::try_from(value).ok())
    })?;
    let request_deadline_ms = lines.uint("request_deadline_ms")?;
    let well_known_port = lines.value("well_known_port", "an integer in 0..65535", |raw| {
        syntax::uint(raw).and_then(|value| u16::try_from(value).ok())
    })?;
    let ip_literal_sni = lines.quoted("ip_literal_sni", "a DNS name", syntax::dns_name)?;
    let write_path = lines.quoted("write_path", "a Dropspot path", syntax::dropspot_path)?;
    let read_path = lines.quoted("read_path", "a Dropspot path", syntax::dropspot_path)?;

    lines.expect("")?;
    lines.expect("[community.quorum]")?;
    let quorum = Quorum {
        numerator: lines.uint("numerator")?,
        denominator: lines.uint("denominator")?,
    };

    lines.expect("")?;
    for expected in PROTOCOL_BLOCK.lines() {
        lines.expect(expected)?;
    }

    let mut bounds = [Bound {
        minimum: 0,
        maximum: 0,
        observable: false,
    }; 9];
    for (bound, name) in bounds.iter_mut().zip(LocalBounds::NAMES) {
        lines.expect("")?;
        lines.expect(&format!("[local_bounds.{name}]"))?;
        *bound = Bound {
            minimum: lines.uint("minimum")?,
            maximum: lines.uint("maximum")?,
            observable: lines.value("observable", "true or false", syntax::boolean)?,
        };
    }
    lines.finish()?;

    Ok(ManifestSettings {
        version,
        dropspots,
        community: Community {
            slots_per_dropspot,
            slot_size_bytes,
            required_contiguous_rounds,
            round_period_ms,
            round_gap_limit_ms,
            mean_poll_interval_ms,
            dial_address_limit,
            request_deadline_ms,
            well_known_port,
            ip_literal_sni,
            write_path,
            read_path,
            quorum,
        },
        local_bounds: LocalBounds::from_ordered(bounds),
    })
}

fn dropspot(lines: &mut Lines<'_>) -> Result<Dropspot, ManifestError> {
    let name = lines.quoted("name", "an identifier", syntax::identifier)?;
    let storage_id = lines.quoted("storage_id", "an identifier", syntax::identifier)?;
    let host = lines.value(
        "host",
        "a DNS name, IPv4 address, or bracketed IPv6 address",
        |raw| syntax::quoted(raw).and_then(syntax::host),
    )?;
    let fault_domain = if lines
        .peek()
        .is_some_and(|line| line.starts_with("fault_domain = "))
    {
        Some(lines.quoted("fault_domain", "an identifier", syntax::identifier)?)
    } else {
        None
    };
    Ok(Dropspot {
        name,
        storage_id,
        host,
        fault_domain,
    })
}

struct Lines<'a> {
    lines: Vec<&'a str>,
    next: usize,
}

impl<'a> Lines<'a> {
    fn peek(&self) -> Option<&'a str> {
        self.lines.get(self.next).copied()
    }

    fn advance(&mut self) {
        self.next += 1;
    }

    fn error(&self, expected: &str) -> ManifestError {
        syntax_error(self.next + 1, expected)
    }

    fn expect(&mut self, expected: &str) -> Result<(), ManifestError> {
        if self.peek() != Some(expected) {
            let described = if expected.is_empty() {
                "an empty line".to_string()
            } else {
                format!("`{expected}`")
            };
            return Err(self.error(&described));
        }
        self.advance();
        Ok(())
    }

    /// Reads `key = raw` and converts `raw`, failing with `expected` when it doesn't fit.
    fn value<T>(
        &mut self,
        key: &str,
        expected: &str,
        convert: impl FnOnce(&'a str) -> Option<T>,
    ) -> Result<T, ManifestError> {
        let value = self
            .peek()
            .and_then(|line| line.strip_prefix(key))
            .and_then(|rest| rest.strip_prefix(" = "))
            .and_then(convert)
            .ok_or_else(|| self.error(&format!("`{key} = ` followed by {expected}")))?;
        self.advance();
        Ok(value)
    }

    fn uint(&mut self, key: &str) -> Result<u64, ManifestError> {
        self.value(key, "an integer of at most 19 digits", syntax::uint)
    }

    fn quoted(
        &mut self,
        key: &str,
        expected: &str,
        valid: fn(&str) -> bool,
    ) -> Result<String, ManifestError> {
        self.value(key, &format!("{expected} in quotes"), |raw| {
            syntax::quoted(raw)
                .filter(|content| valid(content))
                .map(str::to_string)
        })
    }

    fn finish(&self) -> Result<(), ManifestError> {
        match self.peek() {
            None => Ok(()),
            Some(_) => Err(self.error("the end of the manifest")),
        }
    }
}

fn syntax_error(line: usize, expected: &str) -> ManifestError {
    ManifestError::Syntax {
        line,
        expected: expected.to_string(),
    }
}
