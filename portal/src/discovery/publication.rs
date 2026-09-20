use std::{
    collections::BTreeMap,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc, Mutex,
    },
    time::{Duration, Instant},
};

use crate::{ChannelGrant, DiscoveryError, PortalTrustProfile, RendezvousContext};

#[derive(Clone)]
pub struct PublicationRegistry {
    state: Arc<Mutex<RegistryState>>,
}

struct RegistryState {
    profile: Arc<PortalTrustProfile>,
    publications: BTreeMap<[u8; 32], PublicationEntry>,
}

struct PublicationEntry {
    publication: Publication,
    lease: Arc<PublicationLease>,
}

struct PublicationLease {
    handles: AtomicUsize,
}

#[derive(Clone)]
pub struct Publication {
    rendezvous: RendezvousContext,
    grant: ChannelGrant,
    expires_at: Instant,
    active: Arc<std::sync::atomic::AtomicBool>,
}

pub struct PublicationHandle {
    registry: PublicationRegistry,
    publication: Publication,
    lease: Arc<PublicationLease>,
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
    ) -> Result<PublicationHandle, DiscoveryError> {
        self.register_at(rendezvous, grant, Instant::now())
    }

    pub fn register_at(
        &self,
        rendezvous: RendezvousContext,
        grant: ChannelGrant,
        now: Instant,
    ) -> Result<PublicationHandle, DiscoveryError> {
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
            if existing.publication.rendezvous == rendezvous && existing.publication.grant == grant
            {
                return Ok(PublicationHandle::new(
                    self.clone(),
                    existing.publication.clone(),
                    existing.lease.clone(),
                ));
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
            active: Arc::new(std::sync::atomic::AtomicBool::new(true)),
        };
        let lease = Arc::new(PublicationLease {
            handles: AtomicUsize::new(0),
        });
        state.publications.insert(
            publication_nonce,
            PublicationEntry {
                publication: publication.clone(),
                lease: lease.clone(),
            },
        );
        Ok(PublicationHandle::new(self.clone(), publication, lease))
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
        if !publication.publication.active.load(Ordering::Acquire) {
            return Err(DiscoveryError::PublicationInactive);
        }
        if publication.publication.grant.operator_identity_digest() != operator_identity_digest {
            return Err(DiscoveryError::PeerNotAuthorized);
        }
        Ok(publication.publication.clone())
    }

    pub fn retire(&self, publication_nonce: &[u8; 32]) -> bool {
        let mut state = self
            .state
            .lock()
            .expect("publication registry lock is not poisoned");
        let Some(entry) = state.publications.remove(publication_nonce) else {
            return false;
        };
        entry.publication.active.store(false, Ordering::Release);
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
            || !publication.active.load(Ordering::Acquire)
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
                active.publication.rendezvous == publication.rendezvous
                    && active.publication.grant == publication.grant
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

    fn retire_if_lease(&self, publication_nonce: &[u8; 32], lease: &Arc<PublicationLease>) {
        let mut state = self
            .state
            .lock()
            .expect("publication registry lock is not poisoned");
        let is_same_lease = state
            .publications
            .get(publication_nonce)
            .is_some_and(|entry| Arc::ptr_eq(&entry.lease, lease));
        if is_same_lease {
            if let Some(entry) = state.publications.remove(publication_nonce) {
                entry.publication.active.store(false, Ordering::Release);
            }
        }
    }
}

impl PublicationHandle {
    fn new(
        registry: PublicationRegistry,
        publication: Publication,
        lease: Arc<PublicationLease>,
    ) -> Self {
        lease.handles.fetch_add(1, Ordering::Relaxed);
        Self {
            registry,
            publication,
            lease,
        }
    }

    pub fn retire(&self) -> bool {
        let nonce = self.publication.rendezvous.session_nonce();
        let Ok(nonce) = <[u8; 32]>::try_from(nonce) else {
            return false;
        };
        self.registry.retire(&nonce)
    }

    pub fn rendezvous(&self) -> &RendezvousContext {
        self.publication.rendezvous()
    }

    pub fn grant(&self) -> &ChannelGrant {
        self.publication.grant()
    }

    pub const fn expires_at(&self) -> Instant {
        self.publication.expires_at()
    }
}

impl Clone for PublicationHandle {
    fn clone(&self) -> Self {
        Self::new(
            self.registry.clone(),
            self.publication.clone(),
            self.lease.clone(),
        )
    }
}

impl Drop for PublicationHandle {
    fn drop(&mut self) {
        if self.lease.handles.fetch_sub(1, Ordering::AcqRel) == 1 {
            let Ok(nonce) = <[u8; 32]>::try_from(self.publication.rendezvous.session_nonce())
            else {
                return;
            };
            self.registry.retire_if_lease(&nonce, &self.lease);
        }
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
    state.publications.retain(|_, entry| {
        let active =
            entry.publication.active.load(Ordering::Acquire) && entry.publication.expires_at > now;
        if !active {
            entry.publication.active.store(false, Ordering::Release);
        }
        active
    });
}

fn retire_all_locked(state: &mut RegistryState) {
    for entry in state.publications.values() {
        entry.publication.active.store(false, Ordering::Release);
    }
    state.publications.clear();
}
