// SPDX-License-Identifier: BUSL-1.1
//! The constraints of `spec/manifest.md`, including the lexical forms, so that
//! settings built by hand meet the same rules as parsed ones.

use alloc::{format, string::String, vec::Vec};

use super::{MAX_DROPSPOTS, ManifestSettings, syntax};
use crate::session::DATA_LIMIT_BYTES;

/// The bound on every `uint`.
pub(super) const MAX_UINT: u64 = i64::MAX as u64;

pub(super) fn violations(settings: &ManifestSettings) -> Vec<String> {
    let mut violations = Vec::new();
    let mut require = |holds: bool, message: &str| {
        if !holds {
            violations.push(String::from(message));
        }
    };
    let community = &settings.community;
    let session = &settings.session;

    require(
        syntax::uri(&settings.name),
        "manifest.name must be an RFC 3986 URI, with IPv6 in its RFC 5952 form",
    );
    require(
        (1..=MAX_DROPSPOTS).contains(&settings.dropspots.len()),
        "the manifest must list 1..65536 Dropspots",
    );

    let numbers = [
        settings.version.major,
        settings.version.minor,
        settings.version.patch,
        community.slots_per_dropspot,
        community.slot_size_bytes,
        community.dropspots_written_per_round,
        community.dropspots_read_per_poll,
        community.journal_entries,
        community.opened_journal_entries,
        community.window_rounds,
        community.round_period_ms,
        community.knock_lifetime_ms,
        community.request_deadline_ms,
        community.quorum.numerator,
        community.quorum.denominator,
        community.round_quorum.numerator,
        community.round_quorum.denominator,
    ];
    require(
        numbers
            .into_iter()
            .chain(settings.lifecycle.named().map(|(_, value)| value))
            .chain(settings.session.named().map(|(_, value)| value))
            .all(|number| number <= MAX_UINT),
        "every integer must be at most 2^63 - 1",
    );

    require(
        community.slots_per_dropspot >= 2,
        "slots_per_dropspot must be at least 2",
    );
    require(
        (4096..=65536).contains(&community.slot_size_bytes),
        "slot_size_bytes must be in 4096..65536",
    );
    require(
        community.window_rounds > 0,
        "window_rounds must be positive",
    );
    require(
        community.round_period_ms > 0,
        "round_period_ms must be positive",
    );
    require(
        community.knock_lifetime_ms > 0,
        "knock_lifetime_ms must be positive",
    );
    require(
        community.journal_entries > 0,
        "journal_entries must be positive",
    );
    require(
        community.opened_journal_entries > 0,
        "opened_journal_entries must be positive",
    );
    require(
        community.request_deadline_ms > 0,
        "request_deadline_ms must be positive",
    );
    require(
        community.dial_address_limit > 0,
        "dial_address_limit must be positive",
    );
    require(
        community.well_known_port > 0,
        "well_known_port must be positive",
    );
    require(
        syntax::dropspot_path(&community.write_path) && syntax::dropspot_path(&community.read_path),
        "write_path and read_path must be Dropspot paths",
    );
    for (name, quorum) in [
        ("quorum", community.quorum),
        ("round_quorum", community.round_quorum),
    ] {
        require(
            quorum.numerator > 0 && quorum.denominator > 0,
            &format!("the {name} numerator and denominator must be positive"),
        );
        require(
            quorum.numerator <= quorum.denominator,
            &format!("the {name} numerator must be at most its denominator"),
        );
    }
    let dropspots = 1..=settings.dropspots.len() as u64;
    require(
        dropspots.contains(&community.dropspots_written_per_round),
        "dropspots_written_per_round must be in 1..dropspot_count",
    );
    require(
        dropspots.contains(&community.dropspots_read_per_poll),
        "dropspots_read_per_poll must be in 1..dropspot_count",
    );
    require(
        session.named().iter().all(|(_, value)| *value > 0),
        "every [session] setting must be positive",
    );
    require(
        session.stream_limit <= session.stream_total,
        "stream_limit must be at most stream_total",
    );
    require(
        session.stream_window_bytes <= session.session_window_bytes,
        "stream_window_bytes must be at most session_window_bytes",
    );
    require(
        session.stream_window_bytes >= DATA_LIMIT_BYTES as u64,
        "stream_window_bytes must be at least data_limit_bytes",
    );
    violations
}
