// SPDX-License-Identifier: BUSL-1.1
//! A community deployed for a test: its Dropspots, its manifest, and a group's key.
//!
//! On a network in memory (`Community::in_memory`), its members rendezvous and hold sessions
//! with no real socket, so a test can pause Tokio's clock and every one of Portal's timers waits
//! on it. On loopback (`Community::on_loopback`), they use real sockets, and a session over real
//! sockets runs on real time.
//!
//! ```no_run
//! # async fn run() -> std::io::Result<()> {
//! use portal_dropspot::testing::{Community, settings};
//!
//! let community = Community::in_memory(settings(2))?;
//! let one = community.portal().expect("a portal");
//! let other = community.portal().expect("a portal");
//! let mut stream = one.open_stream().await?;
//! # Ok(())
//! # }
//! ```

use std::{
    io,
    net::{Ipv4Addr, SocketAddr},
    sync::Arc,
};

use portal::{
    Clock, Error, Find, GROUP_SECRET_BYTES, Member, Portal, PortalKey,
    core::extensions::Extensions,
    manifest::{
        Community as Settings, Dropspot as Listed, Host, Lifecycle, Manifest, ManifestSettings,
        Quorum, Session, Version,
    },
    testing::Network,
};
use zeroize::Zeroizing;

use crate::{Dropspot, Settings as Served};

/// A small, fast community of `dropspots` Dropspots, at 127.0.0.2 and up: rounds every 100
/// ms, windows of three rounds, a quorum of half the Dropspots, and request deadlines of two
/// seconds. Its `well_known_port` is 0, which `Community` replaces with one free at every
/// Dropspot's address. Change any field before deploying it.
pub fn settings(dropspots: usize) -> ManifestSettings {
    ManifestSettings {
        name: "urn:portal:test:community".to_owned(),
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
        community: Settings {
            slots_per_dropspot: 8,
            slot_size_bytes: 4096,
            dropspots_written_per_round: dropspots as u64,
            dropspots_read_per_poll: dropspots as u64,
            journal_entries: 32,
            opened_journal_entries: 256,
            window_rounds: 3,
            round_period_ms: 100,
            knock_lifetime_ms: 120_000,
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
        session: Session::from_ordered([16, 1 << 20, 1 << 20, 1 << 24]),
        extensions: Extensions::none(),
    }
}

/// The address of Dropspot `index` in `settings`.
fn dropspot_ip(index: usize) -> Ipv4Addr {
    let [a, b] = u16::try_from(index + 2)
        .expect("a test community lists fewer than 65,534 Dropspots")
        .to_be_bytes();
    Ipv4Addr::new(127, 0, a, b)
}

/// A community serving its Dropspots, and one group's key. Its Dropspots stop when it drops.
pub struct Community {
    manifest: Manifest,
    key: Zeroizing<Vec<u8>>,
    network: Option<Network>,
    dropspots: Vec<Dropspot>,
}

impl Community {
    /// Serves the Dropspots `settings` lists on a fresh network in memory, and mints its
    /// manifest and a group's key.
    pub fn in_memory(settings: ManifestSettings) -> io::Result<Self> {
        Self::on(&Network::new(), settings)
    }

    /// Serves the Dropspots `settings` lists on `network`, and mints its manifest and a group's
    /// key.
    pub fn on(network: &Network, settings: ManifestSettings) -> io::Result<Self> {
        Self::deploy(Some(network.clone()), settings)
    }

    /// Serves the Dropspots `settings` lists on the operating system's loopback, and mints its
    /// manifest and a group's key. Each Dropspot's host must be an address the host can bind,
    /// as 127.0.0.2 and up are on Linux and Windows. A session over real sockets runs on real
    /// time: do not pause Tokio's clock around it.
    pub fn on_loopback(settings: ManifestSettings) -> io::Result<Self> {
        Self::deploy(None, settings)
    }

    fn deploy(network: Option<Network>, mut settings: ManifestSettings) -> io::Result<Self> {
        let served = Served::of(&settings.community);
        let serve = |address: SocketAddr| match &network {
            Some(network) => Dropspot::serve_on(network, address, served.clone()),
            None => Dropspot::serve(address, served.clone()),
        };
        let addresses: Vec<SocketAddr> = settings
            .dropspots
            .iter()
            .map(|dropspot| match dropspot.host {
                Host::Ipv4(ip) => SocketAddr::from((ip, settings.community.well_known_port)),
                Host::Ipv6(ip) => SocketAddr::from((ip, settings.community.well_known_port)),
            })
            .collect();
        let dropspots = on_one_port(&addresses, serve)?;
        if let Some(first) = dropspots.first() {
            settings.community.well_known_port = first.local_addr()?.port();
        }
        let invalid = |error: &dyn std::fmt::Display| {
            io::Error::new(io::ErrorKind::InvalidInput, error.to_string())
        };
        let manifest = Manifest::new(settings).map_err(|error| invalid(&error))?;
        let mut secret = [0; GROUP_SECRET_BYTES];
        getrandom::fill(&mut secret).map_err(|error| invalid(&error))?;
        let key = PortalKey::from_secret(manifest.clone(), "test".to_owned(), &mut secret)
            .map_err(|error| invalid(&error))?;
        Ok(Self {
            manifest,
            key: key.to_file(),
            network,
            dropspots,
        })
    }

    /// The community's manifest.
    pub fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    /// The group's key, one turned copy for each call: every member made from it is in the
    /// group.
    pub fn key(&self) -> PortalKey {
        PortalKey::from_file(&self.key).expect("a key this community minted turns")
    }

    /// A new member of the group, on the community's network, on the monotonic clock.
    pub fn member(&self) -> Arc<Member> {
        match &self.network {
            Some(network) => network.member(self.key()),
            None => Member::from_key(self.key()),
        }
    }

    /// A new member of the group, on the community's network, on `clock`, such as one from
    /// `Clock::manual`.
    pub fn member_with(&self, clock: Clock) -> Arc<Member> {
        match &self.network {
            Some(network) => network.member_with(self.key(), clock),
            None => Member::from_key_with(self.key(), clock),
        }
    }

    /// How a member pitches and catches in a test: knocks read at an address of loopback, and
    /// the peer looked for at once.
    pub fn find() -> Find {
        Find::pitch(&[SocketAddr::from((Ipv4Addr::LOCALHOST, 0))]).and(Find::catch())
    }

    /// A portal of a new member of the group, finding its peer as `Community::find` says.
    pub fn portal(&self) -> Result<Portal, Error> {
        self.member().connect(Self::find())
    }

    /// The network in memory the community is deployed on, or `None` on loopback.
    pub fn network(&self) -> Option<&Network> {
        self.network.as_ref()
    }

    /// The community's Dropspots, in index order.
    pub fn dropspots(&self) -> &[Dropspot] {
        &self.dropspots
    }
}

/// Serves a Dropspot at each of `addresses`, all on one port: theirs, or, if it is 0, one free
/// at every address.
fn on_one_port(
    addresses: &[SocketAddr],
    serve: impl Fn(SocketAddr) -> io::Result<Dropspot>,
) -> io::Result<Vec<Dropspot>> {
    let Some(&first) = addresses.first() else {
        return Ok(Vec::new());
    };
    let tries = if first.port() == 0 { 20 } else { 1 };
    let mut last = None;
    for _ in 0..tries {
        let dropspot = serve(first)?;
        let port = dropspot.local_addr()?.port();
        let mut served = vec![dropspot];
        for address in &addresses[1..] {
            match serve(SocketAddr::new(address.ip(), port)) {
                Ok(dropspot) => served.push(dropspot),
                Err(error) => {
                    last = Some(error);
                    break;
                }
            }
        }
        if served.len() == addresses.len() {
            return Ok(served);
        }
    }
    Err(last.unwrap_or_else(|| io::ErrorKind::AddrInUse.into()))
}
