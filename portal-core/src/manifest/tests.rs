// SPDX-License-Identifier: BUSL-1.1
use alloc::{collections::BTreeSet, string::String, vec, vec::Vec};
use core::net::{Ipv4Addr, Ipv6Addr};

use super::*;
use crate::extensions::Extension;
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
        session: Session::from_ordered([64, constraints::MAX_UINT, 1 << 20, 1 << 24]),
        extensions: Extensions::none(),
    }
}

/// The example community's composition.
pub(crate) fn protocol() -> Protocol {
    *Manifest::new(settings()).unwrap().protocol()
}

/// Extensions, each marked secret or not.
pub(crate) fn marked(entries: &[(&str, &[u8], bool)]) -> Extensions {
    Extensions::new(
        entries
            .iter()
            .map(|(name, value, secret)| {
                let extension = match secret {
                    false => Extension::new(value.to_vec()),
                    true => Extension::secret(value.to_vec()),
                };
                (String::from(*name), extension)
            })
            .collect(),
    )
    .unwrap()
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

/// One table of the Protocol block: its `key = "value"` lines, in the block's order.
fn table(name: &str) -> Vec<(&'static str, &'static str)> {
    let header = alloc::format!("[{name}]");
    PROTOCOL_BLOCK
        .split("\n\n")
        .find(|table| table.lines().next() == Some(header.as_str()))
        .unwrap_or_else(|| panic!("the block has no {header}"))
        .lines()
        .skip(1)
        .map(|line| {
            let (key, value) = line.split_once(" = ").expect("key = value");
            (key, value.trim_matches('"'))
        })
        .collect()
}

/// What the block declares for the component `name`: its `algorithm`, then its configuration.
fn declared(name: &str) -> Vec<(&'static str, &'static str)> {
    table(&alloc::format!("protocol.components.{name}"))
}

// Whether the block's component `name` is the one given: its type by `algorithm`, its
// configuration line for line, and each part the component its line names.

fn is_hash(name: &str, Sha256: Sha256) -> bool {
    declared(name) == [("algorithm", "SHA-256")]
}

fn is_mac(name: &str, mac: Hmac) -> bool {
    matches!(
        declared(name)[..],
        [("algorithm", "HMAC"), ("hash", hash)] if is_hash(hash, mac.hash)
    )
}

fn is_aead(name: &str, aead: ChaCha20Poly1305) -> bool {
    let Nonce::Zero = aead.nonce;
    declared(name) == [("algorithm", "ChaCha20Poly1305"), ("nonce", "zero")]
}

fn is_scalars(name: &str, scalars: Ed25519Scalars) -> bool {
    let ScalarEncoding::LittleEndian32 = scalars.encoding;
    declared(name)
        == [
            ("algorithm", "Ed25519 scalar field"),
            ("encoding", "32-bytes-little-endian"),
        ]
}

fn is_sharing(name: &str, shamir: Shamir) -> bool {
    matches!(
        declared(name)[..],
        [("algorithm", "Shamir"), ("field", field)] if is_scalars(field, shamir.field)
    )
}

fn is_signature(name: &str, Ed25519: Ed25519) -> bool {
    declared(name) == [("algorithm", "Ed25519")]
}

fn is_agreement(name: &str, X25519: X25519) -> bool {
    declared(name) == [("algorithm", "X25519")]
}

/// The composition is written out in code, and the block is fixed in the specification. This
/// reads the block as `spec/manifest.md` says a reader does, each component by its type and
/// each role by the component it names, and holds the two together: a change to either alone
/// fails here.
#[test]
fn the_composition_is_the_one_the_block_declares() {
    // Named field by field, so a role added to the composition is added here too.
    let Protocol {
        community_hash,
        group_key,
        pitch_key,
        pitch,
        address_key,
        addresses,
        window_key,
        knock_key,
        knock,
        knock_reply,
        pin,
        session,
        session_agreement,
        rejoin_key,
    } = Protocol::COMPOSITION;
    let roles = table("protocol.roles");
    let named = |role: &str| {
        roles
            .iter()
            .find(|(name, _)| *name == role)
            .unwrap_or_else(|| panic!("the block has no role {role}"))
            .1
    };
    let mac = |role: &'static str, held: MacRole| {
        (role, is_mac(named(role), held.component), Some(held.label))
    };
    // Each role, whether the block names its component for it, and its label if it takes one.
    let composed = [
        (
            "community_hash",
            is_hash(named("community_hash"), community_hash),
            None,
        ),
        mac("group_key", group_key),
        mac("pitch_key", pitch_key),
        ("pitch", is_aead(named("pitch"), pitch), None),
        mac("address_key", address_key),
        ("addresses", is_aead(named("addresses"), addresses), None),
        (
            "window_key",
            is_sharing(named("window_key"), window_key),
            None,
        ),
        mac("knock_key", knock_key),
        mac("knock", knock),
        mac("knock_reply", knock_reply),
        ("pin", is_hash(named("pin"), pin), None),
        (
            "session",
            is_signature(named("session"), session.component),
            Some(session.label),
        ),
        (
            "session_agreement",
            is_agreement(named("session_agreement"), session_agreement),
            None,
        ),
        mac("rejoin_key", rejoin_key),
    ];

    // The block lists these roles and no other, in this order.
    let listed: Vec<_> = roles.iter().map(|(role, _)| *role).collect();
    let held: Vec<_> = composed.iter().map(|(role, _, _)| *role).collect();
    assert_eq!(listed, held);
    for (role, is_the_blocks, _) in composed {
        assert!(is_the_blocks, "{role}");
    }
    // Each role that takes a label has the block's label of its name, and the block labels no
    // other role.
    let labeled: Vec<_> = composed
        .iter()
        .filter_map(|(role, _, label)| label.map(|label| (*role, label)))
        .collect();
    assert_eq!(table("protocol.labels"), labeled);
}

#[test]
fn a_manifest_holds_the_protocol_block_and_no_other() {
    let text = manifest_text();
    for (from, to) in [
        // A role named for another component, or for none.
        ("group_key = \"hmac\"", "group_key = \"sha256\""),
        ("pin = \"sha256\"", "pin = \"missing\""),
        ("session = \"signature\"", "session = \"hmac\""),
        (
            "session_agreement = \"agreement\"",
            "session_agreement = \"signature\"",
        ),
        // A component of another type, or with other configuration.
        ("\nhash = \"sha256\"", "\nhash = \"aead\""),
        ("algorithm = \"HMAC\"", "algorithm = \"HMAC-2\""),
        ("nonce = \"zero\"", "nonce = \"counter\""),
        (
            "algorithm = \"SHA-256\"\n",
            "algorithm = \"SHA-256\"\nrounds = \"64\"\n",
        ),
        // A label changed or missing.
        ("\"portal.knock.reply\"", "\"portal.knock.answer\""),
        ("address_key = \"portal.window.addresses\"\n", ""),
        // A role left out, added, or out of order.
        ("knock = \"hmac\"\n", ""),
        (
            "rejoin_key = \"hmac\"\n",
            "rejoin_key = \"hmac\"\nextra = \"sha256\"\n",
        ),
        (
            "knock = \"hmac\"\nknock_reply = \"hmac\"\n",
            "knock_reply = \"hmac\"\nknock = \"hmac\"\n",
        ),
    ] {
        let changed = text.replace(from, to);
        assert_ne!(changed, text, "{from}");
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

    let mut settings = settings();
    settings.extensions = marked(&[("an-extension", b"value", false), ("hidden", b"x", true)]);
    let text = String::from_utf8(Manifest::new(settings).unwrap().as_bytes().to_vec()).unwrap();
    let text = text.replace(PROTOCOL_BLOCK, "");
    // An extension's name is the minter's, so the grammar names only what follows it.
    let (text, extended) = text.split_once("[extensions]\n").unwrap();
    let held: BTreeSet<&str> = text
        .lines()
        .filter(|line| !line.is_empty())
        .map(|line| match line.find(" = ") {
            Some(end) if !line.starts_with('[') => &line[..end + 3],
            _ => line,
        })
        .chain(["[extensions]"])
        .chain(extended.lines().flat_map(|line| {
            let secret = line.contains(" = { secret = ");
            [" = "].into_iter().chain(secret.then_some("{ secret = "))
        }))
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
    for (change, expected) in [
        (
            (|settings: &mut ManifestSettings| settings.session.stream_limit = 0)
                as fn(&mut ManifestSettings),
            "every [session] setting must be positive",
        ),
        (
            |settings| settings.session.stream_total = settings.session.stream_limit - 1,
            "stream_limit must be at most stream_total",
        ),
        (
            |settings| {
                settings.session.session_window_bytes = settings.session.stream_window_bytes - 1
            },
            "stream_window_bytes must be at most session_window_bytes",
        ),
        (
            |settings| settings.session.stream_window_bytes = 16_383,
            "stream_window_bytes must be at least data_limit_bytes",
        ),
    ] {
        assert!(
            violations(change)
                .iter()
                .any(|violation| violation == expected),
            "{expected}"
        );
    }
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

/// The example community with one extension, whose hash `spec/extensions.md` gives.
fn extended() -> Manifest {
    let mut settings = settings();
    settings.extensions = marked(&[("example", b"hello", false), ("example-empty", b"", true)]);
    Manifest::new(settings).unwrap()
}

#[test]
fn extensions_close_the_manifest_in_name_order_and_round_trip() {
    let manifest = extended();
    let text = core::str::from_utf8(manifest.as_bytes()).unwrap();
    assert!(text.ends_with(
        "session_window_bytes = 16777216\n\n[extensions]\nexample = \"68656c6c6f\"\nexample-empty = { secret = \"\" }\n"
    ));
    let parsed = Manifest::parse(manifest.as_bytes()).unwrap();
    assert_eq!(parsed, manifest);
    assert_eq!(
        parsed.extensions().get("example").map(Extension::value),
        Some(&b"hello"[..])
    );
    assert_eq!(
        manifest.hash_file(),
        "e100898395a7b757c9841ed77dd19675a382e01fd4efdd631b08fb8bb0908308"
    );
}

#[test]
fn extensions_separate_communities_and_change_nothing_a_step_reads() {
    let plain = Manifest::new(settings()).unwrap();
    let extended = extended();
    assert_ne!(plain.community_hash(), extended.community_hash());
    assert_eq!(Parameters::of(&plain), Parameters::of(&extended));
    assert_eq!(plain.settings().community, extended.settings().community);
    assert_eq!(plain.settings().lifecycle, extended.settings().lifecycle);
}

#[test]
fn an_extensions_table_outside_the_grammar_is_refused() {
    let text = String::from_utf8(extended().as_bytes().to_vec()).unwrap();
    let table = "\n[extensions]\nexample = \"68656c6c6f\"\nexample-empty = { secret = \"\" }\n";
    let base = text.strip_suffix(table).unwrap();
    for variant in [
        // Empty, out of order, or repeated.
        alloc::format!("{base}\n[extensions]\n"),
        alloc::format!("{base}\n[extensions]\nb = \"\"\na = \"\"\n"),
        alloc::format!("{base}\n[extensions]\na = \"\"\na = \"\"\n"),
        // Names and values outside their forms.
        alloc::format!("{base}\n[extensions]\nA = \"\"\n"),
        alloc::format!("{base}\n[extensions]\na.b = \"\"\n"),
        alloc::format!("{base}\n[extensions]\na = \"ABCD\"\n"),
        alloc::format!("{base}\n[extensions]\na = \"abc\"\n"),
        alloc::format!("{base}\n[extensions]\na = abcd\n"),
        alloc::format!("{base}\n[extensions]\na=\"ab\"\n"),
        // A secret value spelled any other way.
        alloc::format!("{base}\n[extensions]\na = {{ secret = \"AB\" }}\n"),
        alloc::format!("{base}\n[extensions]\na = {{secret = \"ab\"}}\n"),
        alloc::format!("{base}\n[extensions]\na = {{ secret = ab }}\n"),
        alloc::format!("{base}\n[extensions]\na = {{ secret = true }}\n"),
        alloc::format!("{base}\n[extensions]\na = {{ value = \"ab\" }}\n"),
        // No empty line before it, or one too many.
        alloc::format!("{base}[extensions]\na = \"\"\n"),
        alloc::format!("{base}\n\n[extensions]\na = \"\"\n"),
        // A trailing line after it.
        alloc::format!("{base}{table}\n"),
    ] {
        assert!(
            matches!(parse_text(&variant), Err(ManifestError::Syntax { .. })),
            "{variant:?}"
        );
    }
    assert!(parse_text(&alloc::format!("{base}\n[extensions]\na = \"00ff\"\n")).is_ok());
    assert!(
        parse_text(&alloc::format!(
            "{base}\n[extensions]\na = {{ secret = \"00ff\" }}\n"
        ))
        .is_ok()
    );
}

#[test]
fn an_extensions_table_is_bounded_only_by_its_encoding() {
    let text = String::from_utf8(Manifest::new(settings()).unwrap().as_bytes().to_vec()).unwrap();
    let mut table = alloc::format!("{text}\n[extensions]\n");
    for index in 0..1000 {
        table.push_str(&alloc::format!("e{index:04} = \"\"\n"));
    }
    table.push_str(&alloc::format!(
        "{} = \"{}\"\n",
        "z".repeat(1000),
        "00".repeat(70_000)
    ));
    let manifest = parse_text(&table).unwrap();
    assert_eq!(manifest.extensions().len(), 1001);
}

#[test]
fn a_secret_community_extension_is_written_as_one_and_reads_back_secret() {
    let manifest = extended();
    let parsed = Manifest::parse(manifest.as_bytes()).unwrap();
    let secret = parsed.extensions().get("example-empty").unwrap();
    assert!(secret.is_secret());
    assert!(!parsed.extensions().get("example").unwrap().is_secret());
    // Its value stays out of the manifest's diagnostics.
    let mut settings = settings();
    settings.extensions = marked(&[("shut", b"hush", true)]);
    let manifest = Manifest::new(settings).unwrap();
    let text = core::str::from_utf8(manifest.as_bytes()).unwrap();
    assert!(text.ends_with("\n[extensions]\nshut = { secret = \"68757368\" }\n"));
    let shown = alloc::format!("{manifest:?}");
    assert!(shown.contains("[REDACTED; 4 bytes]"), "{shown}");
    // Nor in its canonical form, as text or as the byte values of that text.
    let hex_as_bytes = "54, 56, 55, 53, 55, 51, 54, 56";
    assert!(
        !shown.contains("68757368") && !shown.contains(hex_as_bytes),
        "{shown}"
    );
}
