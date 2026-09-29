//! The constraints of `spec/manifest.md`, including the lexical forms, so that
//! settings built by hand meet the same rules as parsed ones.

use alloc::{string::String, vec::Vec};

use super::{MAX_DROPSPOTS, ManifestSettings, quorum_count, syntax};

/// The bound on every `uint`, 2^63 - 1.
pub(super) const MAX_UINT: u64 = i64::MAX as u64;

pub(super) fn violations(settings: &ManifestSettings) -> Vec<String> {
    let mut violations = Vec::new();
    let mut require = |holds: bool, message: &str| {
        if !holds {
            violations.push(String::from(message));
        }
    };
    let community = &settings.community;

    require(
        syntax::uri(&settings.name),
        "manifest.name must be an RFC 3986 URI",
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
        community.required_contiguous_rounds,
        community.round_period_ms,
        community.round_gap_limit_ms,
        community.mean_poll_interval_ms,
        community.request_deadline_ms,
        community.quorum.numerator,
        community.quorum.denominator,
    ];
    require(
        numbers
            .into_iter()
            .chain(settings.lifecycle.named().map(|(_, value)| value))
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
        community.required_contiguous_rounds > 0,
        "required_contiguous_rounds must be positive",
    );
    require(
        community.round_period_ms > 0,
        "round_period_ms must be positive",
    );
    require(
        community.round_gap_limit_ms > community.round_period_ms,
        "round_gap_limit_ms must exceed round_period_ms",
    );
    require(
        community.mean_poll_interval_ms > 0,
        "mean_poll_interval_ms must be positive",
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
        "write_path and read_path must be Dropspot paths with one {index} segment",
    );
    require(
        community.write_path != community.read_path,
        "write_path and read_path must differ",
    );
    require(
        community.quorum.numerator > 0 && community.quorum.denominator > 0,
        "the quorum numerator and denominator must be positive",
    );
    require(
        community.quorum.numerator <= community.quorum.denominator,
        "the quorum numerator must be at most its denominator",
    );
    if (1..=community.quorum.denominator).contains(&community.quorum.numerator) {
        let dropspots = settings.dropspots.len();
        let selectable = quorum_count(community.quorum, dropspots)..=dropspots as u64;
        require(
            selectable.contains(&community.dropspots_written_per_round),
            "dropspots_written_per_round must be in quorum_dropspot_count..dropspot_count",
        );
        require(
            selectable.contains(&community.dropspots_read_per_poll),
            "dropspots_read_per_poll must be in quorum_dropspot_count..dropspot_count",
        );
    }
    violations
}
