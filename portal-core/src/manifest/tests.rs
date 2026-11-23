use alloc::{collections::BTreeSet, string::String, vec, vec::Vec};
use core::net::{Ipv4Addr, Ipv6Addr};

use super::*;
use crate::{
    crypto::{ChaCha20Poly1305, Ed25519, Hmac, Nonce, Sha256, X25519},
    parameters::Parameters,
    shamir::{Ed25519Scalars, ScalarEncoding, Shamir},
};

/// The example source's settings, whose community is `spec/manifest.md`'s test vector.
pub(crate) fn settings() -> ManifestSettings {
    let dropspot = |host: Host| Dropspot { host };
    ManifestSettings {
        name: String::from("https://example.com/portal/example-community"),
        version: Version {
            major: 1,
            minor: 0,
            patch: 0,
        },
        dropspots: vec![
            dropspot(Host::Ipv4(Ipv4Addr::new(198, 51, 100, 4))),
            dropspot(Host::Ipv4(Ipv4Addr::new(192, 0, 2, 7))),
            dropspot(Host::Ipv6("2001:db8::1".parse::<Ipv6Addr>().unwrap())),
            dropspot(Host::Ipv6("2001:db8::2".parse::<Ipv6Addr>().unwrap())),
        ],
        community: Community {
            slots_per_dropspot: 16,
            slot_size_bytes: 65_536,
            dropspots_written_per_round: 3,
            dropspots_read_per_poll: 3,
            journal_entries: 64,
            opened_journal_entries: 1_024,
            window_rounds: 3,
            round_period_ms: 1_000,
            knock_lifetime_ms: 5_000,
            dial_address_limit: 8,
            request_deadline_ms: 5_000,
            well_known_port: 443,
            write_path: String::from("/dropspot/write"),
            read_path: String::from("/dropspot/read"),
            quorum: Quorum {
                numerator: 1,
                denominator: 4,
            },
            round_quorum: Quorum {
                numerator: 2,
                denominator: 3,
            },
        },
        lifecycle: Lifecycle::from_ordered([3_600, 30, 30, 120, 64]),
    }
}

/// The example community's composition.
pub(crate) fn protocol() -> Protocol {
    *Manifest::new(settings()).unwrap().protocol()
}

fn parameters(settings: ManifestSettings) -> Parameters {
    Parameters::of(&Manifest::new(settings).unwrap())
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
fn the_protocol_block_matches_the_specification() {
    let block = specification_block("```toml\n");
    assert_eq!(block, PROTOCOL_BLOCK);
}

#[test]
fn every_role_holds_the_component_its_slot_names() {
    let mac = |label| MacRole {
        component: Hmac { hash: Sha256 },
        label,
    };
    let aead = ChaCha20Poly1305 { nonce: Nonce::Zero };
    let shamir = Shamir {
        field: Ed25519Scalars {
            encoding: ScalarEncoding::LittleEndian32,
        },
    };
    assert_eq!(
        *Manifest::new(settings()).unwrap().protocol(),
        Protocol {
            community_hash: Sha256,
            group_key: mac("portal.group"),
            pitch_key: mac("portal.pitch.key"),
            pitch: aead,
            address_key: mac("portal.window.addresses"),
            addresses: aead,
            window_key: shamir,
            knock_key: mac("portal.knock.key"),
            knock: mac("portal.knock"),
            knock_reply: mac("portal.knock.reply"),
            pin: Sha256,
            session: SignRole {
                component: Ed25519,
                label: "portal.session",
            },
            session_agreement: X25519,
            rejoin_key: mac("portal.session.rejoin"),
        }
    );
}

#[test]
fn a_composition_reads_only_when_every_slot_resolves() {
    let text = manifest_text();
    assert!(Protocol::read(&text).is_some());
    for (from, to) in [
        // A role named for a component that does not provide what it needs.
        ("group_key = \"hmac\"", "group_key = \"sha256\""),
        // A slot named for no component.
        ("pin = \"sha256\"", "pin = \"missing\""),
        // A part of the wrong type.
        ("\nhash = \"sha256\"", "\nhash = \"aead\""),
        // A type this crate does not have.
        ("algorithm = \"HMAC\"", "algorithm = \"HMAC-2\""),
        // Configuration its type does not take.
        ("nonce = \"zero\"", "nonce = \"counter\""),
        (
            "algorithm = \"SHA-256\"\n",
            "algorithm = \"SHA-256\"\nrounds = \"64\"\n",
        ),
        // A label that is not the one its role writes, or is missing.
        ("\"portal.knock.reply\"", "\"portal.knock.answer\""),
        ("address_key = \"portal.window.addresses\"\n", ""),
        (
            "session = \"portal.session\"",
            "session = \"portal.sessions\"",
        ),
        // A role that takes a label named for a component of another kind.
        ("session = \"signature\"", "session = \"hmac\""),
        // A role left out, added, or out of order.
        ("knock = \"hmac\"\n", ""),
        (
            "rejoin_key = \"hmac\"\n",
            "rejoin_key = \"hmac\"\nextra = \"sha256\"\n",
        ),
        // A role named for a component that agrees on nothing.
        (
            "session_agreement = \"agreement\"",
            "session_agreement = \"signature\"",
        ),
        (
            "knock = \"hmac\"\nknock_reply = \"hmac\"\n",
            "knock_reply = \"hmac\"\nknock = \"hmac\"\n",
        ),
    ] {
        let changed = text.replace(from, to);
        assert_ne!(changed, text, "{from}");
        assert!(Protocol::read(&changed).is_none(), "{to}");
        // The canonical form admits none of them either.
        assert!(parse_text(&changed).is_err(), "{to}");
    }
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
fn byte_level_variants_leave_the_grammar() {
    let text = manifest_text();
    let slots = line_of(&text, "slots_per_dropspot");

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
    assert!(parse_text(&text.replace("version = \"1.0.0\"", "version = \"1.0.0-rc.1\"")).is_err());
    assert!(parse_text(&text.replace("alpn = \"h3\"", "alpn = \"h2\"")).is_err());
    assert!(parse_text(&text.replace("well_known_port = 443", "well_known_port = 65536")).is_err());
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
        (
            "numerator = 2\ndenominator = 3",
            "numerator = 2\ndenominator = 9223372036854775808",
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
fn the_canonical_form_is_exact() {
    let text = manifest_text();
    for variant in [
        text.replace('\n', "\r\n"),
        alloc::format!("\u{feff}{text}"),
        String::from(text.trim_end_matches('\n')),
        alloc::format!("{text}\n"),
        alloc::format!("# note\n{text}"),
        text.replace("version = \"1.0.0\"\n", "version = \"1.0.0\" \n"),
    ] {
        assert!(parse_text(&variant).is_err(), "{variant:?}");
    }
}

#[test]
fn community_files_are_lowercase_hex_of_the_canonical_form() {
    let manifest = Manifest::new(settings()).unwrap();
    let file = manifest.community_file();
    assert!(
        file.bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
    );
    assert_eq!(file.len(), 2 * manifest.as_bytes().len());
    assert_eq!(
        Manifest::from_community_file(file.as_bytes()),
        Ok(manifest.clone())
    );
    assert_eq!(manifest.hash_file().len(), 64);

    for variant in [
        file.to_uppercase(),
        alloc::format!("{file}\n"),
        alloc::format!("{file}\r\n"),
        String::from(&file[1..]),
    ] {
        assert_eq!(
            Manifest::from_community_file(variant.as_bytes()),
            Err(ManifestError::Encoding)
        );
    }
}

#[test]
fn a_hash_file_is_accepted_only_when_it_matches() {
    let manifest = Manifest::new(settings()).unwrap();
    let community = manifest.community_file();
    let hash = manifest.hash_file();
    assert_eq!(
        Manifest::from_files(community.as_bytes(), hash.as_bytes()),
        Ok(manifest.clone())
    );

    let mut renamed = settings();
    renamed.name = String::from("urn:example:another");
    let other = Manifest::new(renamed).unwrap().hash_file();
    for variant in [hash.to_uppercase(), alloc::format!("{hash}\n"), other] {
        assert_eq!(
            Manifest::from_files(community.as_bytes(), variant.as_bytes()),
            Err(ManifestError::HashMismatch)
        );
    }
}

#[test]
fn names_and_versions_separate_communities() {
    let hash = |change: fn(&mut ManifestSettings)| {
        let mut changed = settings();
        change(&mut changed);
        *Manifest::new(changed).unwrap().community_hash()
    };
    let original = hash(|_| {});
    assert_ne!(hash(|settings| settings.name.push('2')), original);
    assert_ne!(hash(|settings| settings.version.patch = 1), original);
}

#[test]
fn hosts_have_one_representation() {
    let text = manifest_text();
    for (canonical, variant) in [
        ("192.0.2.7", "dropspots.example.test"),
        ("192.0.2.7", "192.0.2.7:80"),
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
    for canonical in ["[2001:db8::1:0:0:1]", "[::ffff:192.0.2.1]"] {
        assert!(Host::parse(canonical).is_some(), "{canonical}");
    }
    for variant in ["[2001:db8:0:0:1::1]", "[::ffff:c000:201]"] {
        assert!(Host::parse(variant).is_none(), "{variant}");
    }
}

#[test]
fn names_are_uris() {
    for name in [
        "urn:example:portal",
        "https://example.com/a?b#c",
        "https://user:pass@example.com:8443/a/%7Eb",
        "https://[2001:db8::1]:443/",
        "https://[v1.fe:80]/",
        "https://192.0.2.7",
        "file:///community",
        "mailto:portal@example.com",
    ] {
        let mut named = settings();
        named.name = String::from(name);
        assert!(Manifest::new(named).is_ok(), "{name}");
    }
    for name in [
        "",
        "example-community",
        "//example.com/a",
        "https://exa mple.com",
        "https://example.com/%zz",
        "https://example.com/%4",
        "1https://example.com",
        "https://example.com:80a/",
        "https://[2001:db8::g]/",
        "https://[2001:DB8::1]/",
        "https://[2001:db8:0:0:0:0:0:1]/",
        "https://[2001:db8::1/",
        "https://[2001:db8::1]x/",
        "https://a@b@example.com/",
        "https://example.com/a#b#c",
        "https://example.com/<a>",
    ] {
        let mut named = settings();
        named.name = String::from(name);
        assert!(Manifest::new(named).is_err(), "{name}");
    }

    // RFC 5952 holds for an IPv6 address in a name as in a host.
    let mut named = settings();
    named.name = String::from("https://[2001:db8::1]/x");
    let text = String::from_utf8(Manifest::new(named).unwrap().as_bytes().to_vec()).unwrap();
    assert!(parse_text(&text).is_ok());
    for variant in ["[2001:DB8::1]/x", "[2001:db8:0:0:0:0:0:1]/x"] {
        assert_eq!(
            syntax_line(parse_text(&text.replace("[2001:db8::1]/x", variant))),
            line_of(&text, "name = "),
            "{variant}"
        );
    }
}

#[test]
fn dropspot_paths_are_plain_segments() {
    for path in [
        "/dropspot/{index}/write",
        "/dropspot/../write",
        "/dropspot/write/",
        "dropspot/write",
        "/dropspot/write?x",
        "/Dropspot/write",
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
        violations(|settings| settings.community.knock_lifetime_ms = 0)
            .iter()
            .any(|violation| violation.contains("knock_lifetime_ms"))
    );
    assert!(
        violations(|settings| settings.community.quorum.numerator = 5)
            .iter()
            .any(|violation| violation.contains("numerator must be at most"))
    );
    assert!(
        violations(|settings| settings.dropspots.clear())
            .iter()
            .any(|violation| violation.contains("1..65536"))
    );
    assert!(
        violations(|settings| settings.community.dropspots_read_per_poll = 5)
            .iter()
            .any(|violation| violation.contains("dropspots_read_per_poll"))
    );
    assert!(
        violations(|settings| settings.community.dropspots_written_per_round = 0)
            .iter()
            .any(|violation| violation.contains("dropspots_written_per_round"))
    );
    assert!(
        violations(|settings| settings.community.round_quorum.numerator = 4)
            .iter()
            .any(|violation| violation.contains("round_quorum numerator must be at most"))
    );
    assert!(
        violations(|settings| {
            settings.community.round_quorum = Quorum {
                numerator: 0,
                denominator: 0,
            };
        })
        .iter()
        .any(|violation| violation
            .contains("round_quorum numerator and denominator must be positive"))
    );
    assert!(
        violations(|settings| settings.community.window_rounds = 0)
            .iter()
            .any(|violation| violation.contains("window_rounds"))
    );
    assert!(
        violations(|settings| settings.lifecycle.rejoin_budget_seconds = 0)
            .iter()
            .any(|violation| violation.contains("rejoin_budget_seconds"))
    );
}

#[test]
fn quorum_count_is_the_exact_ceiling() {
    let mut third = settings();
    third.community.quorum = Quorum {
        numerator: 1,
        denominator: 3,
    };
    assert_eq!(parameters(third).quorum_dropspot_count, 2);

    let mut whole = settings();
    whole.community.quorum = Quorum {
        numerator: constraints::MAX_UINT,
        denominator: constraints::MAX_UINT,
    };
    assert_eq!(parameters(whole).quorum_dropspot_count, 4);
}

#[test]
fn a_window_can_need_more_dropspots_than_a_round_touches_and_fewer_rounds_than_it_spans() {
    let mut narrow = settings();
    narrow.community.quorum = Quorum {
        numerator: 3,
        denominator: 4,
    };
    narrow.community.dropspots_written_per_round = 1;
    narrow.community.dropspots_read_per_poll = 1;
    narrow.community.window_rounds = 7;
    let parameters = parameters(narrow);
    assert_eq!(parameters.quorum_dropspot_count, 3);
    assert_eq!(parameters.round_quorum_count, 5);
}
