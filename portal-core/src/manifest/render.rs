// SPDX-License-Identifier: BUSL-1.1
//! Writes settings in the manifest's one canonical byte form.

use alloc::{string::String, vec::Vec};
use core::fmt::Write;

use super::{ManifestSettings, PROTOCOL_BLOCK};
use crate::encoding;

pub(super) fn render(settings: &ManifestSettings) -> Vec<u8> {
    let mut out = String::new();
    write_manifest(&mut out, settings).expect("writing to a String cannot fail");
    out.into_bytes()
}

fn write_manifest(out: &mut String, settings: &ManifestSettings) -> core::fmt::Result {
    let community = &settings.community;
    writeln!(out, "[manifest]")?;
    writeln!(out, "name = \"{}\"", settings.name)?;
    writeln!(out, "version = \"{}\"", settings.version)?;

    for dropspot in &settings.dropspots {
        writeln!(out)?;
        writeln!(out, "[[dropspots]]")?;
        writeln!(out, "host = \"{}\"", dropspot.host)?;
    }

    writeln!(out)?;
    writeln!(out, "[community]")?;
    writeln!(out, "slots_per_dropspot = {}", community.slots_per_dropspot)?;
    writeln!(out, "slot_size_bytes = {}", community.slot_size_bytes)?;
    writeln!(
        out,
        "dropspots_written_per_round = {}",
        community.dropspots_written_per_round
    )?;
    writeln!(
        out,
        "dropspots_read_per_poll = {}",
        community.dropspots_read_per_poll
    )?;
    writeln!(out, "journal_entries = {}", community.journal_entries)?;
    writeln!(
        out,
        "opened_journal_entries = {}",
        community.opened_journal_entries
    )?;
    writeln!(out, "window_rounds = {}", community.window_rounds)?;
    writeln!(out, "round_period_ms = {}", community.round_period_ms)?;
    writeln!(out, "knock_lifetime_ms = {}", community.knock_lifetime_ms)?;
    writeln!(out, "dial_address_limit = {}", community.dial_address_limit)?;
    writeln!(
        out,
        "request_deadline_ms = {}",
        community.request_deadline_ms
    )?;
    writeln!(out, "well_known_port = {}", community.well_known_port)?;
    writeln!(out, "write_path = \"{}\"", community.write_path)?;
    writeln!(out, "read_path = \"{}\"", community.read_path)?;

    writeln!(out)?;
    writeln!(out, "[community.quorum]")?;
    writeln!(out, "numerator = {}", community.quorum.numerator)?;
    writeln!(out, "denominator = {}", community.quorum.denominator)?;

    writeln!(out)?;
    writeln!(out, "[community.round_quorum]")?;
    writeln!(out, "numerator = {}", community.round_quorum.numerator)?;
    writeln!(out, "denominator = {}", community.round_quorum.denominator)?;

    writeln!(out)?;
    out.push_str(PROTOCOL_BLOCK);

    writeln!(out)?;
    writeln!(out, "[lifecycle]")?;
    for (name, value) in settings.lifecycle.named() {
        writeln!(out, "{name} = {value}")?;
    }

    writeln!(out)?;
    writeln!(out, "[session]")?;
    for (name, value) in settings.session.named() {
        writeln!(out, "{name} = {value}")?;
    }

    if !settings.extensions.is_empty() {
        writeln!(out)?;
        writeln!(out, "[extensions]")?;
        for (name, extension) in settings.extensions.iter() {
            let value = encoding::hex(extension.value());
            match extension.is_secret() {
                false => writeln!(out, "{name} = \"{value}\"")?,
                true => writeln!(out, "{name} = {{ secret = \"{value}\" }}")?,
            }
        }
    }
    Ok(())
}
