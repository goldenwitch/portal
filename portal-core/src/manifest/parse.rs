// SPDX-License-Identifier: BUSL-1.1
//! Reads manifest bytes by the grammar in `spec/manifest.md`, line by line.

use alloc::{
    collections::BTreeMap,
    format,
    string::{String, ToString},
    vec::Vec,
};

use super::{
    Community, Dropspot, Lifecycle, MAX_DROPSPOTS, ManifestError, ManifestSettings, PROTOCOL_BLOCK,
    Quorum, Session, syntax,
};
use crate::{
    encoding,
    extensions::{self, Extension, Extensions},
};

pub(super) fn parse(bytes: &[u8]) -> Result<ManifestSettings, ManifestError> {
    let text = core::str::from_utf8(bytes)
        .ok()
        .filter(|text| text.is_ascii())
        .ok_or_else(|| syntax_error(1, "ASCII text"))?;
    // A missing final LF leaves the last line unterminated, which the canonical comparison reports.
    let body = text.strip_suffix('\n').unwrap_or(text);
    let mut lines = Lines {
        lines: body.split('\n').collect(),
        next: 0,
    };

    lines.expect("[manifest]")?;
    let name = lines.quoted("name", "an RFC 3986 URI", syntax::uri)?;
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
        let host = lines.value("host", "an IPv4 address or bracketed IPv6 address", |raw| {
            syntax::quoted(raw).and_then(syntax::host)
        })?;
        dropspots.push(Dropspot { host });
    }
    if dropspots.is_empty() {
        return Err(lines.error("[[dropspots]]"));
    }

    lines.expect("[community]")?;
    let slots_per_dropspot = lines.uint("slots_per_dropspot")?;
    let slot_size_bytes = lines.uint("slot_size_bytes")?;
    let dropspots_written_per_round = lines.uint("dropspots_written_per_round")?;
    let dropspots_read_per_poll = lines.uint("dropspots_read_per_poll")?;
    let journal_entries = lines.uint("journal_entries")?;
    let opened_journal_entries = lines.uint("opened_journal_entries")?;
    let window_rounds = lines.uint("window_rounds")?;
    let round_period_ms = lines.uint("round_period_ms")?;
    let knock_lifetime_ms = lines.uint("knock_lifetime_ms")?;
    let dial_address_limit = lines.value("dial_address_limit", "an integer in 0..255", |raw| {
        syntax::uint(raw).and_then(|value| u8::try_from(value).ok())
    })?;
    let request_deadline_ms = lines.uint("request_deadline_ms")?;
    let well_known_port = lines.value("well_known_port", "an integer in 0..65535", |raw| {
        syntax::uint(raw).and_then(|value| u16::try_from(value).ok())
    })?;
    let write_path = lines.quoted("write_path", "a Dropspot path", syntax::dropspot_path)?;
    let read_path = lines.quoted("read_path", "a Dropspot path", syntax::dropspot_path)?;

    lines.expect("")?;
    lines.expect("[community.quorum]")?;
    let quorum = Quorum {
        numerator: lines.uint("numerator")?,
        denominator: lines.uint("denominator")?,
    };

    lines.expect("")?;
    lines.expect("[community.round_quorum]")?;
    let round_quorum = Quorum {
        numerator: lines.uint("numerator")?,
        denominator: lines.uint("denominator")?,
    };

    lines.expect("")?;
    for expected in PROTOCOL_BLOCK.lines() {
        lines.expect(expected)?;
    }

    lines.expect("")?;
    lines.expect("[lifecycle]")?;
    let mut lifecycle = [0; 5];
    for (value, name) in lifecycle.iter_mut().zip(Lifecycle::NAMES) {
        *value = lines.uint(name)?;
    }

    lines.expect("")?;
    lines.expect("[session]")?;
    let mut session = [0; 4];
    for (value, name) in session.iter_mut().zip(Session::NAMES) {
        *value = lines.uint(name)?;
    }
    let extensions = match lines.peek() {
        Some(_) => lines.extensions()?,
        None => Extensions::none(),
    };
    lines.finish()?;

    Ok(ManifestSettings {
        name,
        version,
        dropspots,
        community: Community {
            slots_per_dropspot,
            slot_size_bytes,
            dropspots_written_per_round,
            dropspots_read_per_poll,
            journal_entries,
            opened_journal_entries,
            window_rounds,
            round_period_ms,
            knock_lifetime_ms,
            dial_address_limit,
            request_deadline_ms,
            well_known_port,
            write_path,
            read_path,
            quorum,
            round_quorum,
        },
        lifecycle: Lifecycle::from_ordered(lifecycle),
        session: Session::from_ordered(session),
        extensions,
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

    /// The `[extensions]` table, from the empty line before it to the end.
    fn extensions(&mut self) -> Result<Extensions, ManifestError> {
        self.expect("")?;
        self.expect("[extensions]")?;
        let mut entries = BTreeMap::new();
        let mut last: Option<&str> = None;
        while let Some(line) = self.peek() {
            let (name, extension) = line
                .split_once(" = ")
                .filter(|(name, _)| extensions::is_name(name))
                .and_then(|(name, raw)| {
                    // A secret value is `{ secret = "HEX" }`; any other, `"HEX"`.
                    let (quoted, secret) = match raw
                        .strip_prefix("{ secret = ")
                        .and_then(|rest| rest.strip_suffix(" }"))
                    {
                        Some(quoted) => (quoted, true),
                        None => (raw, false),
                    };
                    let value = encoding::parse_hex(syntax::quoted(quoted)?.as_bytes())?.to_vec();
                    let extension = match secret {
                        false => Extension::new(value),
                        true => Extension::secret(value),
                    };
                    Some((name, extension))
                })
                .ok_or_else(|| {
                    self.error(
                        "an extension name, ` = `, and its value in quoted hexadecimal, \
                         or `{ secret = ` that value ` }`",
                    )
                })?;
            if last.is_some_and(|last| last >= name) {
                return Err(self.error("extensions in ascending order of name"));
            }
            last = Some(name);
            entries.insert(name.to_string(), extension);
            self.advance();
        }
        if entries.is_empty() {
            return Err(self.error("at least one extension"));
        }
        Extensions::new(entries).map_err(|error| self.error(&error.to_string()))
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
