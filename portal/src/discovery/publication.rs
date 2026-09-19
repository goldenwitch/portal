use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use crate::{ChannelGrant, DiscoveryError, PortalTrustProfile, RendezvousContext};

#[derive(Clone)]
pub struct PublicationRegistry {
    state: Arc<Mutex<RegistryState>>,
}

struct RegistryState {
    profile: Arc<PortalTrustProfile>,
    publications: BTreeMap<[u8; 32], Publication>,
}

#[derive(Clone)]
pub struct Publication {
    rendezvous: RendezvousContext,
    grant: ChannelGrant,
    expires_at: Instant,
}

impl PublicationRegistry {
    pub fn new(profile: Arc<PortalTrustProfile>) -> Self {
        Self {
            state: Arc::new(Mutex::new(RegistryState {
                profile,
                publications: BTreeMap::new(),
            })),
        }
    }

    pub fn register(
        &self,
        rendezvous: RendezvousContext,
        grant: ChannelGrant,
    ) -> Result<Publication, DiscoveryError> {
        self.register_at(rendezvous, grant, Instant::now())
    }

    pub fn register_at(
        &self,
        rendezvous: RendezvousContext,
        grant: ChannelGrant,
        now: Instant,
    ) -> Result<Publication, DiscoveryError> {
        let mut state = self
            .state
            .lock()
            .expect("publication registry lock is not poisoned");
        retire_expired_locked(&mut state, now);
        if state
            .profile
            .channel_grant_by_selector(&grant.selector_for_policy())
            .is_err()
            || state.profile.identity_certificate_digest() != grant.endpoint_identity_digest()
        {
            return Err(DiscoveryError::PeerNotAuthorized);
        }
        let publication_nonce: [u8; 32] = rendezvous
            .session_nonce()
            .try_into()
            .map_err(|_| DiscoveryError::InvalidMessage)?;
        if let Some(existing) = state.publications.get(&publication_nonce) {
            if existing.rendezvous == rendezvous && existing.grant == grant {
                return Ok(existing.clone());
            }
            return Err(DiscoveryError::InvalidMessage);
        }
        if state.publications.len() >= state.profile.parameters().max_active_publications() as usize
        {
            return Err(DiscoveryError::CapacityExceeded);
        }
        let expires_at = now
            .checked_add(Duration::from_secs(
                state.profile.parameters().publication_lifetime_seconds(),
            ))
            .ok_or(DiscoveryError::CapacityExceeded)?;
        let publication = Publication {
            rendezvous,
            grant,
            expires_at,
        };
        state
            .publications
            .insert(publication_nonce, publication.clone());
        Ok(publication)
    }

    pub fn lookup(
        &self,
        publication_nonce: &[u8; 32],
        operator_identity_digest: &[u8; 32],
    ) -> Result<Publication, DiscoveryError> {
        self.lookup_at(publication_nonce, operator_identity_digest, Instant::now())
    }

    pub fn lookup_at(
        &self,
        publication_nonce: &[u8; 32],
        operator_identity_digest: &[u8; 32],
        now: Instant,
    ) -> Result<Publication, DiscoveryError> {
        let mut state = self
            .state
            .lock()
            .expect("publication registry lock is not poisoned");
        retire_expired_locked(&mut state, now);
        let publication = state
            .publications
            .get(publication_nonce)
            .ok_or(DiscoveryError::PublicationInactive)?;
        if publication.grant.operator_identity_digest() != operator_identity_digest {
            return Err(DiscoveryError::PeerNotAuthorized);
        }
        Ok(publication.clone())
    }

    pub fn retire(&self, publication_nonce: &[u8; 32]) -> bool {
        self.state
            .lock()
            .expect("publication registry lock is not poisoned")
            .publications
            .remove(publication_nonce)
            .is_some()
    }

    pub fn retire_expired(&self) -> usize {
        self.retire_expired_at(Instant::now())
    }

    pub fn retire_expired_at(&self, now: Instant) -> usize {
        let mut state = self
            .state
            .lock()
            .expect("publication registry lock is not poisoned");
        let before = state.publications.len();
        retire_expired_locked(&mut state, now);
        before - state.publications.len()
    }

    pub fn retire_all(&self) {
        self.state
            .lock()
            .expect("publication registry lock is not poisoned")
            .publications
            .clear();
    }

    pub fn replace_profile(&self, profile: Arc<PortalTrustProfile>) {
        let mut state = self
            .state
            .lock()
            .expect("publication registry lock is not poisoned");
        state.profile = profile;
        state.publications.clear();
    }

    pub fn active_len(&self) -> usize {
        self.state
            .lock()
            .expect("publication registry lock is not poisoned")
            .publications
            .len()
    }
}

impl Publication {
    pub fn rendezvous(&self) -> &RendezvousContext {
        &self.rendezvous
    }

    pub fn grant(&self) -> &ChannelGrant {
        &self.grant
    }

    pub const fn expires_at(&self) -> Instant {
        self.expires_at
    }
}

impl std::fmt::Debug for Publication {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Publication")
            .field("rendezvous", &"<redacted>")
            .field("grant", &self.grant)
            .field("expires_at", &self.expires_at)
            .finish()
    }
}

fn retire_expired_locked(state: &mut RegistryState, now: Instant) {
    state
        .publications
        .retain(|_, publication| publication.expires_at > now);
}
