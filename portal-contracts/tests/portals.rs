// SPDX-License-Identifier: BUSL-1.1
//! Two members of a group whose contract their extensions carry meet through a deployed
//! community and speak it.

use std::{
    collections::BTreeMap,
    net::{Ipv4Addr, SocketAddr},
    time::Duration,
};

use portal::{
    Extensions, Find, GROUP_SECRET_BYTES, Member, PortalKey,
    manifest::{
        Community, Dropspot as Listed, Host, Lifecycle, Manifest, ManifestSettings, Quorum, Version,
    },
};
use portal_contracts::{COMMUNITY_EXTENSION, Contract, ContractError, GROUP_EXTENSION, bridge};
use portal_dropspot::{Dropspot, Settings};

const COMMUNITY_CONTRACT: &str =
    "max_message_bytes = 65536\nmax_depth = 4\nbehaviors = [\"notify\", \"request\"]\n";

const GROUP_CONTRACT: &str = r#"
max_message_bytes = 8192

[[messages]]
name = "sum"
tag = 1
behavior = "request"
request = { struct = [{ name = "a", type = "u64" }, { name = "b", type = "u64" }] }
response = "u64"
"#;

bridge! {
    #[message = "sum"]
    struct Sum {
        a: u64,
        b: u64,
    }
}

fn extensions(entries: &[(&str, &str)]) -> Extensions {
    Extensions::new(
        entries
            .iter()
            .map(|(name, value)| (name.to_string(), value.as_bytes().to_vec()))
            .collect::<BTreeMap<_, _>>(),
    )
    .unwrap()
}

fn dropspot_ip(index: usize) -> Ipv4Addr {
    Ipv4Addr::new(127, 0, 0, 2 + index as u8)
}

/// A community nothing serves: enough to mint keys from.
fn unserved(community: Extensions) -> Manifest {
    let mut listed = settings(2, community);
    listed.community.well_known_port = 443;
    Manifest::new(listed).unwrap()
}

/// A small, fast community of `count` Dropspots with `community` extensions.
fn settings(count: usize, community: Extensions) -> ManifestSettings {
    ManifestSettings {
        name: "urn:portal:test:contract".to_owned(),
        version: Version {
            major: 1,
            minor: 0,
            patch: 0,
        },
        dropspots: (0..count)
            .map(|index| Listed {
                host: Host::Ipv4(dropspot_ip(index)),
            })
            .collect(),
        community: Community {
            slots_per_dropspot: 8,
            slot_size_bytes: 4096,
            dropspots_written_per_round: count as u64,
            dropspots_read_per_poll: count as u64,
            journal_entries: 32,
            opened_journal_entries: 256,
            window_rounds: 3,
            round_period_ms: 100,
            knock_lifetime_ms: 60_000,
            dial_address_limit: 4,
            request_deadline_ms: 2_000,
            well_known_port: 0,
            write_path: "/dropspot/write".to_owned(),
            read_path: "/dropspot/read".to_owned(),
            quorum: Quorum {
                numerator: 1,
                denominator: 2,
            },
            round_quorum: Quorum {
                numerator: 2,
                denominator: 3,
            },
        },
        lifecycle: Lifecycle::from_ordered([600, 10, 10, 10, 4]),
        extensions: community,
    }
}

/// Serves `count` Dropspots on one port free at every address, and mints their community.
fn deploy(count: usize, community: Extensions) -> (Manifest, Vec<Dropspot>) {
    let mut listed = settings(count, community);
    let served = Settings::of(&listed.community);
    for _ in 0..20 {
        let first = Dropspot::serve(SocketAddr::from((dropspot_ip(0), 0)), served.clone())
            .expect("a loopback address binds");
        let port = first.local_addr().unwrap().port();
        let mut dropspots = vec![first];
        for index in 1..count {
            match Dropspot::serve(SocketAddr::from((dropspot_ip(index), port)), served.clone()) {
                Ok(next) => dropspots.push(next),
                Err(_) => break,
            }
        }
        if dropspots.len() == count {
            listed.community.well_known_port = port;
            return (Manifest::new(listed).unwrap(), dropspots);
        }
    }
    panic!("no port was free on every loopback Dropspot address");
}

/// A group's key file, minted with `group` extensions.
fn key_file(manifest: &Manifest, group: Extensions) -> Vec<u8> {
    let mut secret = [0; GROUP_SECRET_BYTES];
    getrandom::fill(&mut secret).unwrap();
    let key = PortalKey::with_extensions(manifest.clone(), "team".to_owned(), group, &mut secret)
        .unwrap();
    key.to_file().to_vec()
}

#[tokio::test(flavor = "multi_thread")]
async fn two_members_meet_and_speak_their_groups_contract() {
    let (manifest, _dropspots) =
        deploy(2, extensions(&[(COMMUNITY_EXTENSION, COMMUNITY_CONTRACT)]));
    let file = key_file(&manifest, extensions(&[(GROUP_EXTENSION, GROUP_CONTRACT)]));
    let [server, client] =
        std::array::from_fn(|_| Member::from_key(PortalKey::from_file(&file).unwrap()));

    let mut serving = Contract::of(server.key()).unwrap().handlers();
    serving
        .on_request(|sum: Sum| async move { sum.a + sum.b })
        .unwrap();
    let loopback = SocketAddr::from((Ipv4Addr::LOCALHOST, 0));
    let server = serving.run(server.connect(Find::pitch(&[loopback])).unwrap());
    let client = Contract::of(client.key())
        .unwrap()
        .handlers()
        .run(client.connect(Find::catch()).unwrap());

    let asked = async {
        let mut totals = Vec::new();
        for a in 0..20 {
            totals.push(
                client
                    .request::<Sum, u64>(&Sum { a, b: 100 })
                    .await
                    .unwrap(),
            );
        }
        totals
    };
    let totals = tokio::time::timeout(Duration::from_secs(60), asked)
        .await
        .expect("the members met and answered within a minute");
    assert_eq!(totals, (100..120).collect::<Vec<_>>());

    client.close();
    server.close();
    let ended = async { tokio::join!(client.finished(), server.finished()) };
    let (client_ended, server_ended) = tokio::time::timeout(Duration::from_secs(60), ended)
        .await
        .expect("both sides ended");
    assert_eq!(client_ended, Ok(()));
    assert_eq!(server_ended, Ok(()));
}

#[test]
fn a_key_opens_its_contract_only_when_the_group_has_one_that_fits() {
    let manifest = unserved(Extensions::none());
    let plain = PortalKey::from_file(&key_file(&manifest, Extensions::none())).unwrap();
    assert_eq!(Contract::of(&plain), Err(ContractError::NoGroupContract));

    // Without a community contract, the default ceiling applies.
    let group = extensions(&[(GROUP_EXTENSION, GROUP_CONTRACT)]);
    let defaulted = PortalKey::from_file(&key_file(&manifest, group.clone())).unwrap();
    let contract = Contract::of(&defaulted).unwrap();
    assert_eq!(contract.community.max_message_bytes, 1 << 20);

    let tight = "max_message_bytes = 4096\nmax_depth = 4\nbehaviors = [\"request\"]\n";
    let ceiling = unserved(extensions(&[(COMMUNITY_EXTENSION, tight)]));
    let misfit = PortalKey::from_file(&key_file(&ceiling, group)).unwrap();
    assert!(matches!(
        Contract::of(&misfit),
        Err(ContractError::Misfit(detail)) if detail.contains("8192")
    ));

    // Members of one community under different group contracts hold different preambles,
    // as their group keys differ.
    let other = GROUP_CONTRACT.replace("tag = 1", "tag = 2");
    let other = PortalKey::from_file(&key_file(
        &manifest,
        extensions(&[(GROUP_EXTENSION, &other)]),
    ))
    .unwrap();
    assert_ne!(
        Contract::of(&other).unwrap().preamble(),
        contract.preamble()
    );
}
