//! Writes settings in the manifest's one canonical byte form.

use alloc::{string::String, vec::Vec};
use core::fmt::Write;

use super::{ManifestSettings, PROTOCOL_BLOCK};

pub(super) fn render(settings: &ManifestSettings) -> Vec<u8> {
    let mut out = String::new();
    write_manifest(&mut out, settings).expect("writing to a String cannot fail");
    out.into_bytes()
}

fn write_manifest(out: &mut String, settings: &ManifestSettings) -> core::fmt::Result {
    let community = &settings.community;
    writeln!(out, "[manifest]")?;
    writeln!(out, "version = \"{}\"", settings.version)?;

    for dropspot in &settings.dropspots {
        writeln!(out)?;
        writeln!(out, "[[dropspots]]")?;
        writeln!(out, "name = \"{}\"", dropspot.name)?;
        writeln!(out, "storage_id = \"{}\"", dropspot.storage_id)?;
        writeln!(out, "host = \"{}\"", dropspot.host)?;
        if let Some(fault_domain) = &dropspot.fault_domain {
            writeln!(out, "fault_domain = \"{fault_domain}\"")?;
        }
    }

    writeln!(out)?;
    writeln!(out, "[community]")?;
    writeln!(out, "slots_per_dropspot = {}", community.slots_per_dropspot)?;
    writeln!(out, "slot_size_bytes = {}", community.slot_size_bytes)?;
    writeln!(
        out,
        "required_contiguous_rounds = {}",
        community.required_contiguous_rounds
    )?;
    writeln!(out, "round_period_ms = {}", community.round_period_ms)?;
    writeln!(out, "round_gap_limit_ms = {}", community.round_gap_limit_ms)?;
    writeln!(
        out,
        "mean_poll_interval_ms = {}",
        community.mean_poll_interval_ms
    )?;
    writeln!(out, "dial_address_limit = {}", community.dial_address_limit)?;
    writeln!(
        out,
        "request_deadline_ms = {}",
        community.request_deadline_ms
    )?;
    writeln!(out, "well_known_port = {}", community.well_known_port)?;
    writeln!(out, "ip_literal_sni = \"{}\"", community.ip_literal_sni)?;
    writeln!(out, "write_path = \"{}\"", community.write_path)?;
    writeln!(out, "read_path = \"{}\"", community.read_path)?;

    writeln!(out)?;
    writeln!(out, "[community.quorum]")?;
    writeln!(out, "numerator = {}", community.quorum.numerator)?;
    writeln!(out, "denominator = {}", community.quorum.denominator)?;

    writeln!(out)?;
    out.push_str(PROTOCOL_BLOCK);

    for (name, bound) in settings.local_bounds.named() {
        writeln!(out)?;
        writeln!(out, "[local_bounds.{name}]")?;
        writeln!(out, "minimum = {}", bound.minimum)?;
        writeln!(out, "maximum = {}", bound.maximum)?;
        writeln!(out, "observable = {}", bound.observable)?;
    }
    Ok(())
}
