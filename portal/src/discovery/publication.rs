use std::{
    collections::BTreeMap,
    sync::{atomic::Ordering, Arc, Mutex},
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
    active_snapshot: Arc<std::sync::atomic::AtomicBool>,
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
        if !state.profile.is_active() {
            return Err(DiscoveryError::PublicationInactive);
        }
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
            active_snapshot: state.profile.active_snapshot_token(),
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
        if !state.profile.is_active() {
            return Err(DiscoveryError::PublicationInactive);
        }
        let publication = state
            .publications
            .get(publication_nonce)
            .ok_or(DiscoveryError::PublicationInactive)?;
        if !publication.active_snapshot.load(Ordering::Acquire) {
            return Err(DiscoveryError::PublicationInactive);
        }
        if publication.grant.operator_identity_digest() != operator_identity_digest {
            return Err(DiscoveryError::PeerNotAuthorized);
        }
        Ok(publication.clone())
    }

    pub fn retire(&self, publication_nonce: &[u8; 32]) -> bool {
        let mut state = self
            .state
            .lock()
            .expect("publication registry lock is not poisoned");
        let Some(publication) = state.publications.remove(publication_nonce) else {
            return false;
        };
        publication.active_snapshot.store(false, Ordering::Release);
        true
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
        let mut state = self
            .state
            .lock()
            .expect("publication registry lock is not poisoned");
        retire_all_locked(&mut state);
    }

    pub fn replace_profile(&self, profile: Arc<PortalTrustProfile>) {
        let mut state = self
            .state
            .lock()
            .expect("publication registry lock is not poisoned");
        if !Arc::ptr_eq(&state.profile, &profile) {
            state.profile.retire();
        }
        retire_all_locked(&mut state);
        state.profile = profile;
    }

    pub(crate) fn commit_ready<E, F>(
        &self,
        profile: &Arc<PortalTrustProfile>,
        publication: &Publication,
        live_check: F,
    ) -> Result<(), E>
    where
        E: From<DiscoveryError>,
        F: FnOnce() -> Result<(), E>,
    {
        let now = Instant::now();
        let mut state = self
            .state
            .lock()
            .expect("publication registry lock is not poisoned");
        retire_expired_locked(&mut state, now);
        if !state.profile.is_active()
            || !Arc::ptr_eq(&state.profile, profile)
            || !publication.active_snapshot.load(Ordering::Acquire)
        {
            return Err(E::from(DiscoveryError::PublicationInactive));
        }
        let publication_nonce: [u8; 32] = publication
            .rendezvous
            .session_nonce()
            .try_into()
            .map_err(|_| E::from(DiscoveryError::InvalidMessage))?;
        let active = state
            .publications
            .get(&publication_nonce)
            .filter(|active| {
                active.rendezvous == publication.rendezvous && active.grant == publication.grant
            })
            .is_some();
        if !active {
            return Err(E::from(DiscoveryError::PublicationInactive));
        }
        live_check()
    }

    pub fn active_len(&self) -> usize {
        let mut state = self
            .state
            .lock()
            .expect("publication registry lock is not poisoned");
        retire_expired_locked(&mut state, Instant::now());
        state.publications.len()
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
    state.publications.retain(|_, publication| {
        let active =
            publication.active_snapshot.load(Ordering::Acquire) && publication.expires_at > now;
        if !active {
            publication.active_snapshot.store(false, Ordering::Release);
        }
        active
    });
}

fn retire_all_locked(state: &mut RegistryState) {
    for publication in state.publications.values() {
        publication.active_snapshot.store(false, Ordering::Release);
    }
    state.publications.clear();
}
