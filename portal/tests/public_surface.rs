mod common;

use portal::{
    ActionValidity, BoardConfig, BoardRendezvousProvider, BoardServerTarget, ChannelError,
    ClockRole, PortalChannel, PortalChannelCodec, PortalClientSession, PortalServerRequest,
    PortalServerSession, QuorumAccumulator, RendezvousContext, WakeTimeAgreement,
    BOARD_ENDPOINT_COUNT, BOARD_SLOT_COUNT, MAX_QUORUM_WIDTH,
};

#[test]
fn stable_surface_constructs_the_shared_portal_path() {
    let servers = (0..BOARD_ENDPOINT_COUNT)
        .map(|index| BoardServerTarget::new(format!("board-{index:02}"), "127.0.0.1:4646"))
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    let board = BoardConfig::new(servers).unwrap();
    let (channel, endpoint_profile, operator_profile, grant, peer) =
        common::public_surface_fixture();
    let endpoint = portal::BoardProfile::standard().endpoint(0).unwrap();
    let rendezvous =
        RendezvousContext::new_with_nonce("127.0.0.1:4545", "endpoint.test", [0x44; 32]).unwrap();
    let packet = PortalChannelCodec::for_endpoint(endpoint_profile, grant.clone())
        .unwrap()
        .seal(endpoint, 0, 0, &rendezvous)
        .unwrap();
    let codec = PortalChannelCodec::for_operator(operator_profile, grant, peer).unwrap();
    let decoded = codec.decode_with_generation(endpoint, &packet).unwrap();
    assert!(decoded.is_some());
    let mut quorum = QuorumAccumulator::new(channel.clone(), codec).unwrap();
    let observation = quorum.inspect_snapshot(endpoint, [packet]).unwrap();

    assert_eq!(observation.authenticated_candidates(), 1);
    assert!(observation.block().is_some());
    assert!(quorum.commit(observation.block().expect("valid quorum block")));
    assert_eq!(quorum.decryption().last_generation_round(), Some((0, 0)));

    let rendezvous = RendezvousContext::new("127.0.0.1:4545", "localhost").unwrap();

    let agreement = WakeTimeAgreement::negotiate(
        rendezvous.session_nonce(),
        1_000,
        1_100,
        1_110,
        1_010,
        5,
        1_000,
    )
    .unwrap();
    let action = ActionValidity::new(
        "portal.test",
        1,
        rendezvous.session_nonce(),
        agreement.action_window().unwrap().earliest_millis(),
        agreement.valid_until_shared_millis(),
    )
    .unwrap();
    agreement
        .accepts_action(&action, ClockRole::Operator, 1_005)
        .unwrap();

    let (profile, selector) = common::public_tunnel_profile();
    let provider = BoardRendezvousProvider::from_config(&board, profile.clone()).unwrap();
    let session_channel = PortalChannel::new("target-a", "portal.wake.v1", [0x11; 32], 3).unwrap();
    let session = portal::PortalSession::new(provider, session_channel, profile, selector).unwrap();
    assert_eq!(session.state(), portal::PortalSessionState::Ready);
    let _: Option<PortalClientSession> = None;
    let _: Option<PortalServerRequest> = None;
    let _: Option<PortalServerSession> = None;
    let _: Result<(), ChannelError> = Ok(());
}

#[test]
fn public_quorum_width_boundaries_follow_board_scale() {
    assert_eq!(MAX_QUORUM_WIDTH, BOARD_SLOT_COUNT / 4);
    let channel = |width| PortalChannel::new("target", "domain", [0x11; 32], width);
    assert_eq!(channel(0), Err(ChannelError::InvalidRequiredRounds));
    assert!(channel(1).is_ok());
    assert!(channel(4).is_ok());
    assert_eq!(channel(5), Err(ChannelError::InvalidRequiredRounds));
}

#[test]
fn session_rejects_a_provider_with_a_different_profile_arc() {
    let servers = (0..BOARD_ENDPOINT_COUNT)
        .map(|index| BoardServerTarget::new(format!("board-{index:02}"), "127.0.0.1:4646"))
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    let board = BoardConfig::new(servers).unwrap();
    let (channel, endpoint_profile, operator_profile, grant, _) = common::public_surface_fixture();
    let provider = BoardRendezvousProvider::from_config(&board, endpoint_profile).unwrap();

    let result = portal::PortalSession::new(
        provider,
        channel,
        operator_profile,
        grant.selector_for_policy(),
    );

    assert!(matches!(
        result,
        Err(portal::PortalSessionError::ProfileMismatch)
    ));
}
