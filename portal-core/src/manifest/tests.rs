use alloc::{collections::BTreeSet, string::String, vec, vec::Vec};
use core::net::{Ipv4Addr, Ipv6Addr};

use super::*;

fn bound(minimum: u64) -> Bound {
    Bound {
        minimum,
        maximum: 3_600,
        observable: false,
    }
}

fn settings() -> ManifestSettings {
    let dropspot = |index: usize, host: Host| Dropspot {
        name: alloc::format!("dropspot-{index:02}"),
        storage_id: alloc::format!("storage-{index:02}"),
        host,
        fault_domain: (index == 0).then(|| String::from("east")),
    };
    ManifestSettings {
        version: Version {
            major: 1,
            minor: 0,
            patch: 0,
        },
        dropspots: vec![
            dropspot(0, Host::Dns(String::from("dropspots.example.test"))),
            dropspot(1, Host::Ipv4(Ipv4Addr::new(192, 0, 2, 7))),
            dropspot(2, Host::Ipv6("2001:db8::1".parse::<Ipv6Addr>().unwrap())),
            dropspot(3, Host::Dns(String::from("backup.example.test"))),
        ],
        community: Community {
            slots_per_dropspot: 16,
            slot_size_bytes: 65_536,
            required_contiguous_rounds: 3,
            round_period_ms: 1_000,
            round_gap_limit_ms: 5_000,
            mean_poll_interval_ms: 1_000,
            dial_address_limit: 8,
            request_deadline_ms: 5_000,
            well_known_port: 80,
            ip_literal_sni: String::from("dropspot.invalid"),
            write_path: String::from("/dropspot/{index}/write"),
            read_path: String::from("/dropspot/{index}/read"),
            quorum: Quorum {
                numerator: 1,
                denominator: 4,
            },
        },
        local_bounds: LocalBounds::from_ordered([
            bound(1),
            bound(1),
            bound(1),
            bound(1),
            bound(1),
            bound(0),
            bound(1),
            bound(1),
            bound(1),
        ]),
    }
}

fn manifest_text() -> String {
    String::from_utf8(Manifest::new(settings()).unwrap().as_bytes().to_vec()).unwrap()
}

fn parse_text(text: &str) -> Result<Manifest, ManifestError> {
    Manifest::parse(text.as_bytes())
}

fn syntax_line(result: Result<Manifest, ManifestError>) -> usize {
    match result {
        Err(ManifestError::Syntax { line, .. }) => line,
        other => panic!("expected a syntax error, got {other:?}"),
    }
}

fn line_of(text: &str, needle: &str) -> usize {
    1 + text
        .lines()
        .position(|line| line.contains(needle))
        .expect("needle is in the manifest")
}

fn specification() -> String {
    // Checkouts may convert the specification to CRLF line endings.
    include_str!("../../../spec/manifest.md").replace("\r\n", "\n")
}

/// The first fenced block that opens with `fence`.
fn specification_block(fence: &str) -> String {
    specification()
        .split(fence)
        .nth(1)
        .and_then(|rest| rest.split("```").next())
        .map(String::from)
        .expect("the specification has the block")
}

#[test]
fn settings_and_bytes_round_trip() {
    let manifest = Manifest::new(settings()).unwrap();
    let parsed = Manifest::parse(manifest.as_bytes()).unwrap();
    assert_eq!(parsed, manifest);
    assert_eq!(parsed.settings(), &settings());
    assert_eq!(parsed.dropspot_count(), 4);
    assert_eq!(parsed.quorum_dropspot_count(), 1);
}

#[test]
fn the_protocol_block_matches_the_specification() {
    let block = specification_block("```toml\n");
    assert_eq!(block, PROTOCOL_BLOCK);
}

#[test]
fn the_test_vector_parses_to_the_stated_hash() {
    let vector = include_bytes!("../../../spec/vectors/manifest.toml");
    let manifest = Manifest::parse(vector).unwrap();
    assert_eq!(manifest, Manifest::new(settings()).unwrap());

    let specification = specification();
    let stated = specification
        .split("## Test vector")
        .nth(1)
        .and_then(|rest| rest.split("```text\n").nth(1))
        .and_then(|rest| rest.lines().next())
        .expect("the specification states the vector's hash");
    let hash: String = manifest
        .community_hash()
        .iter()
        .map(|byte| alloc::format!("{byte:02x}"))
        .collect();
    assert_eq!(hash, stated);
}

#[test]
fn the_grammar_names_every_table_and_key_the_manifest_holds() {
    let grammar = specification_block("```abnf\n");
    let named: BTreeSet<&str> = grammar
        .split("%s\"")
        .skip(1)
        .filter_map(|rest| rest.split('"').next())
        .filter(|literal| literal.starts_with('[') || literal.ends_with(" = "))
        .collect();

    let text = manifest_text().replace(PROTOCOL_BLOCK, "");
    let held: BTreeSet<&str> = text
        .lines()
        .filter(|line| !line.is_empty())
        .map(|line| match line.find(" = ") {
            Some(end) if !line.starts_with('[') => &line[..end + 3],
            _ => line,
        })
        .collect();
    assert_eq!(named, held);
}

#[test]
fn tunneling_is_http3_over_quic() {
    let tls = PROTOCOL_BLOCK
        .split("[protocol.tls]\n")
        .nth(1)
        .and_then(|rest| rest.split("\n\n").next())
        .expect("the Protocol block has a TLS table");
    assert!(tls.lines().any(|line| line == "alpn = \"h3\""));
    assert!(tls.lines().any(|line| line == "version = \"1.3\""));
}

#[test]
fn the_community_hash_covers_every_byte_including_the_version() {
    let manifest = Manifest::new(settings()).unwrap();
    assert_eq!(
        manifest.community_hash(),
        &community_hash(manifest.as_bytes())
    );

    let mut next_version = settings();
    next_version.version.patch = 1;
    assert_ne!(
        Manifest::new(next_version).unwrap().community_hash(),
        manifest.community_hash()
    );
}

#[test]
fn byte_level_variants_leave_the_grammar() {
    let text = manifest_text();
    let slots = line_of(&text, "slots_per_dropspot");

    assert!(parse_text(&alloc::format!("{text}\n")).is_err());
    assert_eq!(
        syntax_line(parse_text(
            &text.replace("[community]\n", "[community]\r\n\r")
        )),
        slots
    );
    assert_eq!(
        syntax_line(parse_text(
            &text.replace("slots_per_dropspot = 16", "slots_per_dropspot = 016")
        )),
        slots
    );
    assert_eq!(
        syntax_line(parse_text(
            &text.replace("slots_per_dropspot = 16", "slots_per_dropspot=16")
        )),
        slots
    );
    assert_eq!(
        syntax_line(parse_text(
            &text.replace("[community]\n", "[community]\n# note\n")
        )),
        slots
    );
    assert!(parse_text(&text.replace("version = \"1.0.0\"", "version = \"1.0.0-rc.1\"")).is_err());
    assert!(parse_text(&text.replace("version = \"1.0.0\"", "version = \"01.0.0\"")).is_err());
    assert!(parse_text(&text.replace("alpn = \"h3\"", "alpn = \"h2\"")).is_err());
    assert!(parse_text(&text.replace("[4, 6]", "[6, 4]")).is_err());
    assert!(parse_text(&text.replace("well_known_port = 80", "well_known_port = 65536")).is_err());
    assert_eq!(
        parse_text(""),
        Err(ManifestError::Syntax {
            line: 1,
            expected: String::from("`[manifest]`")
        })
    );
}

#[test]
fn integers_above_the_bound_break_a_constraint() {
    let text = manifest_text();
    for (from, to) in [
        (
            "slots_per_dropspot = 16",
            "slots_per_dropspot = 9223372036854775808",
        ),
        (
            "version = \"1.0.0\"",
            "version = \"1.9223372036854775808.0\"",
        ),
    ] {
        assert!(
            matches!(
                parse_text(&text.replace(from, to)),
                Err(ManifestError::Constraints(_))
            ),
            "{to}"
        );
    }
}

#[test]
fn host_artifacts_do_not_change_the_manifest() {
    let text = manifest_text();
    let manifest = parse_text(&text).unwrap();
    let mixed_endings = text.replacen('\n', "\r\n", 3);
    for variant in [
        text.replace('\n', "\r\n"),
        mixed_endings,
        alloc::format!("\u{feff}{text}"),
        String::from(text.trim_end_matches('\n')),
        alloc::format!(
            "\u{feff}{}",
            text.replace('\n', "\r\n").trim_end_matches("\r\n")
        ),
    ] {
        let parsed = parse_text(&variant).unwrap();
        assert_eq!(parsed, manifest);
        assert_eq!(parsed.as_bytes(), text.as_bytes());
    }

    assert!(parse_text(&text.replacen('\n', "\r", 1)).is_err());
    assert!(parse_text(&text.replacen("[community]", "\u{feff}[community]", 1)).is_err());
}

#[test]
fn hosts_have_one_representation() {
    let text = manifest_text();
    for (canonical, variant) in [
        ("dropspots.example.test", "Dropspots.example.test"),
        ("dropspots.example.test", "dropspots.example.test."),
        ("dropspots.example.test", "dropspots.example.test:80"),
        ("192.0.2.7", "192.0.2.07"),
        ("[2001:db8::1]", "[2001:DB8::1]"),
        ("[2001:db8::1]", "[2001:db8:0:0:0:0:0:1]"),
        ("[2001:db8::1]", "2001:db8::1"),
    ] {
        let changed = text.replace(
            &alloc::format!("host = \"{canonical}\""),
            &alloc::format!("host = \"{variant}\""),
        );
        assert_ne!(changed, text);
        assert!(parse_text(&changed).is_err(), "{variant}");
    }

    // RFC 5952: compress the first longest zero run, and write IPv4-mapped addresses dotted.
    for canonical in ["[2001:db8::1:0:0:1]", "[::ffff:192.0.2.1]", "[2001:db8::]"] {
        assert!(Host::parse(canonical).is_some(), "{canonical}");
    }
    for variant in ["[2001:db8:0:0:1::1]", "[::ffff:c000:201]", "[2001:db8:0::]"] {
        assert!(Host::parse(variant).is_none(), "{variant}");
    }
}

#[test]
fn dropspot_paths_hold_one_index_segment_and_no_dot_segments() {
    for path in [
        "/dropspot/write",
        "/dropspot/{index}/{index}",
        "/dropspot/../{index}/write",
        "/dropspot/{index}/write/",
        "dropspot/{index}/write",
        "/dropspot/{index}/write?x",
    ] {
        let mut changed = settings();
        changed.community.write_path = String::from(path);
        assert!(Manifest::new(changed).is_err(), "{path}");
    }
}

#[test]
fn constraints_reject_settings_the_grammar_admits() {
    let violations = |change: fn(&mut ManifestSettings)| -> Vec<String> {
        let mut changed = settings();
        change(&mut changed);
        match Manifest::new(changed) {
            Err(ManifestError::Constraints(violations)) => violations,
            other => panic!("expected constraint violations, got {other:?}"),
        }
    };

    assert!(
        violations(|settings| settings.community.round_gap_limit_ms = 1_000)
            .iter()
            .any(|violation| violation.contains("round_gap_limit_ms"))
    );
    assert!(
        violations(|settings| settings.community.quorum.numerator = 5)
            .iter()
            .any(|violation| violation.contains("numerator must be at most"))
    );
    assert!(violations(|settings| {
        let first = settings.dropspots[0].storage_id.clone();
        settings.dropspots[1].storage_id = first;
    })
    .iter()
    .any(|violation| violation.contains("storage ids")));
    assert!(
        violations(|settings| settings.local_bounds.leaf_lifetime_seconds.minimum = 0)
            .iter()
            .any(|violation| violation.contains("leaf_lifetime_seconds"))
    );
    assert!(
        violations(|settings| settings.community.slot_size_bytes = u64::MAX)
            .iter()
            .any(|violation| violation.contains("2^63"))
    );
    assert!(violations(|settings| settings.dropspots.clear())
        .iter()
        .any(|violation| violation.contains("1..65536")));

    let mut zero_skew = settings();
    zero_skew.local_bounds.clock_skew_seconds.minimum = 0;
    assert!(Manifest::new(zero_skew).is_ok());
}

#[test]
fn quorum_count_is_the_exact_ceiling() {
    let mut third = settings();
    third.community.quorum = Quorum {
        numerator: 1,
        denominator: 3,
    };
    assert_eq!(Manifest::new(third).unwrap().quorum_dropspot_count(), 2);

    let mut whole = settings();
    whole.community.quorum = Quorum {
        numerator: MAX_UINT_FOR_TESTS,
        denominator: MAX_UINT_FOR_TESTS,
    };
    assert_eq!(Manifest::new(whole).unwrap().quorum_dropspot_count(), 4);
}

const MAX_UINT_FOR_TESTS: u64 = i64::MAX as u64;
