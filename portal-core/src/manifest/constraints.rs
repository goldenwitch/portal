//! The constraints of `spec/manifest.md`, including the lexical forms, so that
//! settings built by hand meet the same rules as parsed ones.

use alloc::{collections::BTreeSet, format, string::String, vec::Vec};

use super::{Host, MAX_DROPSPOTS, ManifestSettings, syntax};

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

    for (index, dropspot) in settings.dropspots.iter().enumerate() {
        let valid_host = match &dropspot.host {
            Host::Dns(name) => syntax::dns_name(name),
            Host::Ipv4(_) | Host::Ipv6(_) => true,
        };
        let valid = syntax::identifier(&dropspot.name)
            && syntax::identifier(&dropspot.storage_id)
            && dropspot
                .fault_domain
                .as_deref()
                .is_none_or(syntax::identifier)
            && valid_host;
        require(
            valid,
            &format!("dropspots[{index}] needs a valid name, storage id, fault domain, and host"),
        );
    }
    require(
        (1..=MAX_DROPSPOTS).contains(&settings.dropspots.len()),
        "the manifest must list 1..65536 Dropspots",
    );
    require(
        distinct(settings.dropspots.iter().map(|dropspot| &dropspot.name)),
        "Dropspot names must be distinct",
    );
    require(
        distinct(
            settings
                .dropspots
                .iter()
                .map(|dropspot| &dropspot.storage_id),
        ),
        "Dropspot storage ids must be distinct",
    );

    let numbers = [
        settings.version.major,
        settings.version.minor,
        settings.version.patch,
        community.slots_per_dropspot,
        community.slot_size_bytes,
        community.required_contiguous_rounds,
        community.round_period_ms,
        community.round_gap_limit_ms,
        community.mean_poll_interval_ms,
        community.request_deadline_ms,
        community.quorum.numerator,
        community.quorum.denominator,
    ];
    let bounds = settings.local_bounds.named();
    require(
        numbers
            .into_iter()
            .chain(
                bounds
                    .iter()
                    .flat_map(|(_, bound)| [bound.minimum, bound.maximum]),
            )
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
        syntax::dns_name(&community.ip_literal_sni),
        "ip_literal_sni must be a DNS name",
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

    for (name, bound) in bounds {
        require(
            bound.minimum <= bound.maximum,
            &format!("local_bounds.{name} minimum must be at most its maximum"),
        );
        require(
            bound.minimum > 0 || name == "clock_skew_seconds",
            &format!("local_bounds.{name} minimum must be positive"),
        );
    }
    violations
}

fn distinct<'a>(values: impl Iterator<Item = &'a String>) -> bool {
    let mut seen = BTreeSet::new();
    values.into_iter().all(|value| seen.insert(value))
}
