//! A community deployed on loopback for tests: Dropspots at 127.0.0.2 and up, all on one port,
//! and identical copies of one group's `PortalKey`.

use std::{
    net::{Ipv4Addr, SocketAddr},
    sync::Arc,
    time::Duration,
};

use portal::{
    GROUP_SECRET_BYTES, Portal, PortalKey,
    manifest::{
        Community, Dropspot as Listed, Host, Lifecycle, Manifest, ManifestSettings, Quorum, Version,
    },
};
use portal_dropspot::{Dropspot, Settings};

/// A small, fast community: 4 Dropspots of 8 slots of 4096 bytes, 100 ms rounds, and windows
/// of 3 rounds that need 2 Dropspots and 2 rounds.
pub fn settings(dropspots: usize, port: u16) -> ManifestSettings {
    ManifestSettings {
        name: "urn:portal:test:loopback".to_owned(),
        version: Version {
            major: 1,
            minor: 0,
            patch: 0,
        },
        dropspots: (0..dropspots)
            .map(|index| Listed {
                host: Host::Ipv4(dropspot_ip(index)),
            })
            .collect(),
        community: Community {
            slots_per_dropspot: 8,
            slot_size_bytes: 4096,
            dropspots_written_per_round: dropspots as u64,
            dropspots_read_per_poll: dropspots as u64,
            journal_entries: 32,
            opened_journal_entries: 256,
            window_rounds: 3,
            round_period_ms: 100,
            knock_lifetime_ms: 5_000,
            dial_address_limit: 4,
            request_deadline_ms: 2_000,
            well_known_port: port,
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
        lifecycle: Lifecycle::from_ordered([600, 10, 10, 4]),
    }
}

pub fn dropspot_ip(index: usize) -> Ipv4Addr {
    Ipv4Addr::new(127, 0, 0, 2 + index as u8)
}

/// A community and its running Dropspots.
pub struct Deployed {
    pub manifest: Manifest,
    pub dropspots: Vec<Dropspot>,
}

/// Serves `count` Dropspots on one free port and mints the community that lists them, after
/// `adjust` changes its settings.
pub fn deploy(count: usize, adjust: impl Fn(&mut ManifestSettings)) -> Deployed {
    for _ in 0..20 {
        let mut probe = settings(count, 0);
        adjust(&mut probe);
        let manifest_for_settings = Manifest::new(settings_with_port(&probe, 1)).unwrap();
        let dropspot_settings = Settings::of(&manifest_for_settings);
        let first = Dropspot::serve(
            SocketAddr::from((dropspot_ip(0), 0)),
            dropspot_settings.clone(),
        )
        .expect("a loopback Dropspot binds");
        let port = first.local_addr().unwrap().port();
        let mut dropspots = vec![first];
        for index in 1..count {
            match Dropspot::serve(
                SocketAddr::from((dropspot_ip(index), port)),
                dropspot_settings.clone(),
            ) {
                Ok(dropspot) => dropspots.push(dropspot),
                Err(_) => break,
            }
        }
        if dropspots.len() == count {
            let manifest = Manifest::new(settings_with_port(&probe, port)).unwrap();
            return Deployed {
                manifest,
                dropspots,
            };
        }
    }
    panic!("no port was free on every loopback Dropspot address");
}

fn settings_with_port(settings: &ManifestSettings, port: u16) -> ManifestSettings {
    let mut settings = settings.clone();
    settings.community.well_known_port = port;
    settings
}

/// One group's `PortalKey` in `copies` identical copies.
pub fn group(manifest: &Manifest, label: &str, copies: usize) -> Vec<PortalKey> {
    let mut secret = [0; GROUP_SECRET_BYTES];
    getrandom::fill(&mut secret).unwrap();
    let key = PortalKey::from_secret(manifest.clone(), label.to_owned(), &mut secret).unwrap();
    let file = key.to_file().unwrap();
    (0..copies)
        .map(|_| PortalKey::from_file(&file).unwrap())
        .collect()
}

/// Identical copies of one group's key, each opened as a runtime Portal.
pub fn portals(manifest: &Manifest, copies: usize) -> Vec<Arc<Portal>> {
    group(manifest, "test-group", copies)
        .into_iter()
        .map(|key| Portal::from_key(key).unwrap())
        .collect()
}

pub fn loopback() -> SocketAddr {
    SocketAddr::from((Ipv4Addr::LOCALHOST, 0))
}

/// How long a test waits for a rendezvous before it fails.
pub const RENDEZVOUS: Duration = Duration::from_secs(60);
