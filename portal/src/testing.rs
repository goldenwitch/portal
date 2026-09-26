use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::Arc;

use crate::mint::{MintedPortal, MintedRoot};
use crate::{
    ChannelGrant, DropspotEndpoint, DropspotPacket, PortalChannelCodec, PortalTrustProfile,
    RendezvousContext,
};

#[doc(hidden)]
pub fn mint_root() -> Result<MintedRoot, crate::mint::MintError> {
    crate::mint::mint_root()
}

#[doc(hidden)]
pub fn mint_portal(root: &MintedRoot) -> Result<MintedPortal, crate::mint::MintError> {
    crate::mint::mint_portal(root)
}

#[doc(hidden)]
pub fn channel_grant(
    channel_id: impl Into<String>,
    domain: impl Into<String>,
    secret: [u8; 32],
    quorum_width: u8,
    operator_identity_digest: [u8; 32],
    endpoint_identity_digest: [u8; 32],
) -> ChannelGrant {
    ChannelGrant::new(
        channel_id,
        domain,
        secret,
        quorum_width,
        operator_identity_digest,
        endpoint_identity_digest,
    )
    .expect("test channel grant")
}

#[doc(hidden)]
pub fn seal_discovery_packet(
    profile: Arc<PortalTrustProfile>,
    grant: ChannelGrant,
    endpoint: DropspotEndpoint,
    generation: u64,
    round: u64,
    rendezvous: &RendezvousContext,
) -> DropspotPacket {
    PortalChannelCodec::for_endpoint(profile, grant)
        .expect("test endpoint codec")
        .seal(endpoint, generation, round, rendezvous)
        .expect("test discovery packet")
}

#[doc(hidden)]
pub struct ControlledClock {
    unix_seconds: AtomicI64,
    available: AtomicBool,
}

impl ControlledClock {
    #[doc(hidden)]
    pub fn new(unix_seconds: i64) -> Arc<Self> {
        Arc::new(Self {
            unix_seconds: AtomicI64::new(unix_seconds),
            available: AtomicBool::new(true),
        })
    }

    #[doc(hidden)]
    pub fn set(&self, unix_seconds: i64) {
        self.unix_seconds.store(unix_seconds, Ordering::SeqCst);
        self.available.store(true, Ordering::SeqCst);
    }

    #[doc(hidden)]
    pub fn set_unavailable(&self) {
        self.available.store(false, Ordering::SeqCst);
    }

    #[doc(hidden)]
    pub fn now(&self) -> i64 {
        self.unix_seconds.load(Ordering::SeqCst)
    }
}

impl crate::LocalClock for ControlledClock {
    fn sample(&self) -> Result<crate::ClockSample, crate::ClockError> {
        if !self.available.load(Ordering::SeqCst) {
            return Err(crate::ClockError::Unavailable);
        }
        Ok(crate::ClockSample::trusted(
            self.unix_seconds.load(Ordering::SeqCst),
        ))
    }
}
