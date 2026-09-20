use std::sync::Arc;

use portal::trust::mint::{mint_portal, mint_root};
use portal::{
    ChannelGrant, OperatorPolicy, PeerPolicy, PortalChannel, PortalTrustProfile, RendezvousContext,
    SystemClock,
};

pub(crate) struct Fixture {
    pub(crate) endpoint_profile: Arc<PortalTrustProfile>,
    pub(crate) operator_profile: Arc<PortalTrustProfile>,
    pub(crate) grant: ChannelGrant,
    pub(crate) channel: PortalChannel,
    pub(crate) rendezvous: RendezvousContext,
}

pub(crate) fn fixture(required_rounds: u8) -> Fixture {
    let root = mint_root().expect("root");
    let endpoint = mint_portal(&root).expect("endpoint");
    let operator = mint_portal(&root).expect("operator");
    let grant = ChannelGrant::new(
        "benchmark",
        "portal.benchmark.test",
        [0x5a; 32],
        required_rounds,
        operator.identity_certificate_digest(),
        endpoint.identity_certificate_digest(),
    )
    .expect("grant");
    let selector = grant.selector_for_policy();
    let peer_policy = PeerPolicy::new(
        "endpoint.test",
        endpoint.identity_certificate_digest(),
        endpoint.discovery_encryption_public_key(),
        endpoint.discovery_verification_public_key(),
        vec![selector.clone()],
    )
    .expect("peer policy");
    let operator_policy = OperatorPolicy::new(
        operator.identity_certificate_digest(),
        "operator.test",
        operator.discovery_encryption_public_key(),
        operator.discovery_verification_public_key(),
        vec![selector],
    )
    .expect("operator policy");
    let endpoint_profile = endpoint
        .profile_builder("endpoint.test")
        .expect("endpoint builder")
        .clock(Arc::new(SystemClock))
        .peer_policy(peer_policy.clone())
        .operator_policy(operator_policy.clone())
        .channel_grant(grant.clone())
        .build()
        .expect("endpoint profile");
    let operator_profile = operator
        .profile_builder("operator.test")
        .expect("operator builder")
        .clock(Arc::new(SystemClock))
        .peer_policy(peer_policy)
        .operator_policy(operator_policy)
        .channel_grant(grant.clone())
        .build()
        .expect("operator profile");
    let channel = PortalChannel::from_grant(&grant);
    let rendezvous =
        RendezvousContext::new_with_nonce("127.0.0.1:4545", "endpoint.test", [0x44; 32])
            .expect("rendezvous");
    Fixture {
        endpoint_profile,
        operator_profile,
        grant,
        channel,
        rendezvous,
    }
}
