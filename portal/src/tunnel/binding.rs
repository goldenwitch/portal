use std::{
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::Duration,
};

use h3_quinn::quinn;
use sha2::{Digest, Sha256};
use tokio::time::Instant;

use crate::{
    trust::{
        build_tunnel_context, encode_hex, ChannelGrant, PortalTrustProfile, RendezvousBootstrap,
    },
    PortalChannel, RendezvousContext,
};

use super::{
    verify::{local_path_interval, PeerCredential, ValidityInterval},
    TunnelError, TunnelFailure,
};

// authentication.md §Exporter-bound authorization fixes this TLS exporter label.
const EXPORTER_LABEL: &[u8] = b"EXPORTER-Portal-Authorization-v2";

pub(crate) struct TunnelBinding {
    profile: Arc<PortalTrustProfile>,
    grant: ChannelGrant,
    context: Vec<u8>,
    exporter: [u8; 32],
    local_interval: ValidityInterval,
    peer: PeerCredential,
    deadline: Instant,
    active_snapshot: Arc<AtomicBool>,
}

impl TunnelBinding {
    pub(crate) fn new(
        profile: Arc<PortalTrustProfile>,
        channel: &PortalChannel,
        grant: ChannelGrant,
        bootstrap: &RendezvousBootstrap,
        connection: &quinn::Connection,
        peer: PeerCredential,
    ) -> Result<Self, TunnelError> {
        if !profile.is_active() {
            return Err(TunnelFailure::PublicationInactive.into());
        }
        if channel.id() != grant.channel_id()
            || channel.domain() != grant.domain()
            || channel.key_bytes() != grant.secret_bytes()
        {
            return Err(TunnelFailure::ChannelMismatch.into());
        }
        let provisioned = profile
            .channel_grant_by_selector(&grant.selector_for_policy())
            .map_err(|_| TunnelFailure::PeerNotAuthorized)?;
        if provisioned != &grant {
            return Err(TunnelFailure::ChannelMismatch.into());
        }
        let context = build_tunnel_context(
            bootstrap,
            grant.domain(),
            grant.channel_id(),
            grant.operator_identity_digest(),
            grant.endpoint_identity_digest(),
        )
        .map_err(|_| TunnelFailure::ChannelBindingFailed)?;
        let context_digest = Sha256::digest(&context);
        let mut exporter = [0u8; 32];
        connection
            .export_keying_material(&mut exporter, EXPORTER_LABEL, &context_digest)
            .map_err(|_| TunnelFailure::ChannelBindingFailed)?;
        let local_interval = {
            let (lower, upper) = local_path_interval(&profile)?;
            ValidityInterval { lower, upper }
        };
        let now = profile
            .trusted_time()
            .map_err(|_| TunnelFailure::ClockUnavailable)?;
        let skew = profile.parameters().clock_skew_seconds();
        let remaining_local = remaining_seconds(local_interval.upper, now, skew)?;
        let remaining_peer = remaining_seconds(peer.interval.upper, now, skew)?;
        let remaining = remaining_local
            .min(remaining_peer)
            .min(profile.parameters().max_connection_seconds());
        if remaining == 0 {
            return Err(TunnelFailure::DeadlineExceeded.into());
        }
        let deadline = Instant::now()
            .checked_add(Duration::from_secs(remaining))
            .ok_or(TunnelFailure::DeadlineExceeded)?;
        let active_snapshot = profile.active_snapshot_token();
        Ok(Self {
            profile,
            grant,
            context,
            exporter,
            local_interval,
            peer,
            deadline,
            active_snapshot,
        })
    }

    pub(crate) fn proof(&self, stage: u8, fields: &[u8]) -> Result<[u8; 32], TunnelError> {
        self.grant
            .mac_capability()
            .proof(&self.exporter, &self.context, stage, fields)
            .map_err(|_| TunnelFailure::ChannelBindingFailed.into())
    }

    pub(crate) fn proof_hex(&self, stage: u8, fields: &[u8]) -> Result<String, TunnelError> {
        Ok(encode_hex(&self.proof(stage, fields)?))
    }

    pub(crate) fn verify_hex(
        &self,
        stage: u8,
        fields: &[u8],
        supplied: &str,
    ) -> Result<(), TunnelError> {
        let supplied = super::headers::decode_hex32(supplied)?;
        let expected = self.proof(stage, fields)?;
        if !crate::trust::constant_time_proof_eq(&expected, &supplied) {
            return Err(TunnelFailure::ChannelBindingFailed.into());
        }
        Ok(())
    }

    pub(crate) fn ensure_live(&self) -> Result<(), TunnelError> {
        if !self.active_snapshot.load(Ordering::Acquire) {
            return Err(TunnelFailure::PublicationInactive.into());
        }
        if Instant::now() >= self.deadline {
            return Err(TunnelFailure::DeadlineExceeded.into());
        }
        let now = self
            .profile
            .trusted_time()
            .map_err(|_| TunnelFailure::ClockUnavailable)?;
        let skew = self.profile.parameters().clock_skew_seconds();
        check_interval(self.local_interval, now, skew)?;
        check_interval(self.peer.interval, now, skew)?;
        Ok(())
    }

    pub(crate) fn remaining_lifetime_millis(&self) -> Result<i64, TunnelError> {
        let remaining = self
            .deadline
            .saturating_duration_since(Instant::now())
            .as_millis();
        let remaining = i64::try_from(remaining).map_err(|_| TunnelFailure::DeadlineExceeded)?;
        if remaining == 0 {
            return Err(TunnelFailure::DeadlineExceeded.into());
        }
        Ok(remaining)
    }

    pub(crate) fn profile(&self) -> &Arc<PortalTrustProfile> {
        &self.profile
    }

    pub(crate) fn commit_ready(
        &self,
        publications: &crate::PublicationRegistry,
        publication: &crate::Publication,
    ) -> Result<(), TunnelError> {
        publications.commit_ready(&self.profile, publication, || self.ensure_live())
    }

    pub(crate) fn peer(&self) -> &PeerCredential {
        &self.peer
    }
}

pub(crate) fn bootstrap_for(
    rendezvous: &RendezvousContext,
) -> Result<RendezvousBootstrap, TunnelError> {
    Ok(rendezvous.bootstrap().clone())
}

fn remaining_seconds(upper: i64, now: i64, skew: u64) -> Result<u64, TunnelError> {
    let remaining = i128::from(upper)
        .checked_add(i128::from(skew))
        .and_then(|value| value.checked_sub(i128::from(now)))
        .ok_or(TunnelFailure::DeadlineExceeded)?;
    if remaining <= 0 {
        return Err(TunnelFailure::DeadlineExceeded.into());
    }
    u64::try_from(remaining).map_err(|_| TunnelFailure::DeadlineExceeded.into())
}

fn check_interval(interval: ValidityInterval, now: i64, skew: u64) -> Result<(), TunnelError> {
    let now = i128::from(now);
    let skew = i128::from(skew);
    let latest = now
        .checked_add(skew)
        .ok_or(TunnelFailure::DeadlineExceeded)?;
    let earliest = now
        .checked_sub(skew)
        .ok_or(TunnelFailure::DeadlineExceeded)?;
    if i128::from(interval.lower) > latest || earliest > i128::from(interval.upper) {
        return Err(TunnelFailure::DeadlineExceeded.into());
    }
    Ok(())
}
