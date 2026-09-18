use portal::{
    ActionValidity, BoardConfig, BoardMovement, BoardProfile, BoardRendezvousProvider,
    BoardServerTarget, ChannelError, ClockRole, PacketCodec, Portal, PortalChannel,
    PortalClientSession, PortalServerRequest, PortalServerSession, ProtocolHint, ProtocolPayload,
    ProtocolProfile, QuorumAccumulator, RendezvousContext, WakeTimeAgreement, BOARD_ENDPOINT_COUNT,
};

struct TestProfile {
    hint: ProtocolHint,
}

impl ProtocolProfile for TestProfile {
    fn hint(&self) -> &ProtocolHint {
        &self.hint
    }
}

#[test]
fn stable_surface_constructs_the_shared_portal_path() {
    let servers = (0..BOARD_ENDPOINT_COUNT)
        .map(|index| BoardServerTarget::new(format!("board-{index:02}"), "127.0.0.1:4646"))
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    let board = BoardConfig::new(servers).unwrap();
    let channel = PortalChannel::new("target-a", "portal.wake.v1", [0x11; 32], 3).unwrap();
    let endpoint = BoardProfile::standard().endpoint(0).unwrap();
    let payload = ProtocolPayload::new(b"wake".to_vec());
    let packet = channel.codec(0).encode(endpoint, &payload).unwrap();
    let mut quorum = QuorumAccumulator::new(channel.clone()).unwrap();
    let observation = quorum.inspect_snapshot(endpoint, [packet]);

    assert_eq!(observation.authenticated_candidates(), 1);
    assert!(observation.block().is_none());

    let rendezvous = RendezvousContext::new("127.0.0.1:4545", "localhost", vec![1, 2, 3]).unwrap();
    let profile = TestProfile {
        hint: ProtocolHint::new("portal.test", "1", "test").unwrap(),
    };
    let session = BoardMovement::new()
        .negotiate(rendezvous.clone())
        .begin_tunnel()
        .bind(profile);

    assert_eq!(session.rendezvous().address(), rendezvous.address());
    assert_eq!(session.hint().identifier(), "portal.test");
    assert_eq!(Portal::new().phase(), portal::Phase::Ready);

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

    let provider = BoardRendezvousProvider::from_config(&board).unwrap();
    let session = portal::PortalSession::new(provider, channel);
    assert_eq!(session.state(), portal::PortalSessionState::Ready);
    let _: Option<PortalClientSession> = None;
    let _: Option<PortalServerRequest> = None;
    let _: Option<PortalServerSession> = None;
    let _: Result<(), ChannelError> = Ok(());
}
