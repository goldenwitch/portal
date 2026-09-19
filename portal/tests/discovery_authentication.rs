use std::{sync::Arc, time::Instant};

use portal::{
    BoardEndpoint, BoardPacket, ChannelGrant, DiscoveryDecryptionKey, DiscoveryError,
    DiscoverySigningKey, LifecycleParameters, PeerPolicy, PortalChannel, PortalChannelCodec,
    PortalTrustProfile, PublicationRegistry, QuorumAccumulator, RendezvousContext,
};

struct Fixture {
    endpoint: Arc<PortalTrustProfile>,
    operator: Arc<PortalTrustProfile>,
    grant: ChannelGrant,
    peer: PeerPolicy,
    channel: PortalChannel,
    rendezvous: RendezvousContext,
    endpoint_minted: portal::mint::MintedPortal,
    operator_minted: portal::mint::MintedPortal,
}

fn fixture(width: u8) -> Fixture {
    fixture_with_name(width, "endpoint.test", "127.0.0.1:4545")
}

fn fixture_with_name(width: u8, endpoint_name: &str, address: &str) -> Fixture {
    let root = portal::mint::mint_root().expect("root");
    let endpoint_minted = portal::mint::mint_portal(&root).expect("endpoint");
    let operator_minted = portal::mint::mint_portal(&root).expect("operator");
    let grant = ChannelGrant::new(
        "audit",
        "portal.test",
        [0x11; 32],
        width,
        operator_minted.identity_certificate_digest(),
        endpoint_minted.identity_certificate_digest(),
    )
    .expect("grant");
    let selector = grant.selector_for_policy();
    let peer = PeerPolicy::new(
        endpoint_name,
        endpoint_minted.identity_certificate_digest(),
        endpoint_minted.discovery_encryption_public_key(),
        endpoint_minted.discovery_verification_public_key(),
        vec![selector.clone()],
    )
    .expect("peer policy");
    let endpoint_operator = portal::OperatorPolicy::new(
        operator_minted.identity_certificate_digest(),
        "operator.test",
        operator_minted.discovery_encryption_public_key(),
        operator_minted.discovery_verification_public_key(),
        vec![selector.clone()],
    )
    .expect("endpoint operator policy");
    let operator_operator = portal::OperatorPolicy::new(
        operator_minted.identity_certificate_digest(),
        "operator.test",
        operator_minted.discovery_encryption_public_key(),
        operator_minted.discovery_verification_public_key(),
        vec![selector],
    )
    .expect("operator policy");
    let endpoint = endpoint_minted
        .profile_builder(endpoint_name)
        .expect("endpoint builder")
        .clock(Arc::new(portal::SystemClock))
        .peer_policy(peer.clone())
        .operator_policy(endpoint_operator)
        .channel_grant(grant.clone())
        .build()
        .expect("endpoint profile");
    let operator = operator_minted
        .profile_builder("operator.test")
        .expect("operator builder")
        .clock(Arc::new(portal::SystemClock))
        .peer_policy(peer.clone())
        .operator_policy(operator_operator)
        .channel_grant(grant.clone())
        .build()
        .expect("operator profile");
    let rendezvous =
        RendezvousContext::new_with_nonce(address, endpoint_name, [0x44; 32]).expect("rendezvous");
    Fixture {
        endpoint,
        operator,
        grant: grant.clone(),
        peer,
        channel: PortalChannel::from_grant(&grant),
        rendezvous,
        endpoint_minted,
        operator_minted,
    }
}

fn maximum_server_name() -> String {
    format!(
        "{}.{}.{}.{}",
        "a".repeat(63),
        "b".repeat(63),
        "c".repeat(63),
        "d".repeat(61)
    )
}

fn framing_fixture() -> (Fixture, ChannelGrant) {
    let root = portal::mint::mint_root().expect("root");
    let endpoint_minted = portal::mint::mint_portal(&root).expect("endpoint");
    let operator_minted = portal::mint::mint_portal(&root).expect("operator");
    let first_grant = ChannelGrant::new(
        "b\0c",
        "a",
        [0x22; 32],
        1,
        operator_minted.identity_certificate_digest(),
        endpoint_minted.identity_certificate_digest(),
    )
    .expect("first grant");
    let second_grant = ChannelGrant::new(
        "c",
        "a\0b",
        [0x22; 32],
        1,
        operator_minted.identity_certificate_digest(),
        endpoint_minted.identity_certificate_digest(),
    )
    .expect("second grant");
    let selectors = vec![
        first_grant.selector_for_policy(),
        second_grant.selector_for_policy(),
    ];
    let peer = PeerPolicy::new(
        "endpoint.test",
        endpoint_minted.identity_certificate_digest(),
        endpoint_minted.discovery_encryption_public_key(),
        endpoint_minted.discovery_verification_public_key(),
        selectors.clone(),
    )
    .expect("peer policy");
    let endpoint_operator = portal::OperatorPolicy::new(
        operator_minted.identity_certificate_digest(),
        "operator.test",
        operator_minted.discovery_encryption_public_key(),
        operator_minted.discovery_verification_public_key(),
        selectors.clone(),
    )
    .expect("endpoint operator policy");
    let operator_operator = portal::OperatorPolicy::new(
        operator_minted.identity_certificate_digest(),
        "operator.test",
        operator_minted.discovery_encryption_public_key(),
        operator_minted.discovery_verification_public_key(),
        selectors,
    )
    .expect("operator policy");
    let endpoint = endpoint_minted
        .profile_builder("endpoint.test")
        .expect("endpoint builder")
        .clock(Arc::new(portal::SystemClock))
        .peer_policy(peer.clone())
        .operator_policy(endpoint_operator)
        .channel_grant(first_grant.clone())
        .channel_grant(second_grant.clone())
        .build()
        .expect("endpoint profile");
    let operator = operator_minted
        .profile_builder("operator.test")
        .expect("operator builder")
        .clock(Arc::new(portal::SystemClock))
        .peer_policy(peer.clone())
        .operator_policy(operator_operator)
        .channel_grant(first_grant.clone())
        .channel_grant(second_grant.clone())
        .build()
        .expect("operator profile");
    let rendezvous =
        RendezvousContext::new_with_nonce("127.0.0.1:4545", "endpoint.test", [0x55; 32])
            .expect("rendezvous");
    (
        Fixture {
            endpoint,
            operator,
            grant: first_grant,
            peer,
            channel: PortalChannel::new("framing", "framing", [0x33; 32], 1).expect("channel"),
            rendezvous,
            endpoint_minted,
            operator_minted,
        },
        second_grant,
    )
}

fn endpoint_packet(fixture: &Fixture, endpoint: usize, generation: u64, round: u64) -> BoardPacket {
    PortalChannelCodec::for_endpoint(fixture.endpoint.clone(), fixture.grant.clone())
        .expect("endpoint codec")
        .seal(
            BoardEndpoint::from_index(endpoint).expect("endpoint index"),
            generation,
            round,
            &fixture.rendezvous,
        )
        .expect("seal")
}

fn operator_codec(fixture: &Fixture) -> PortalChannelCodec {
    PortalChannelCodec::for_operator(
        fixture.operator.clone(),
        fixture.grant.clone(),
        fixture.peer.clone(),
    )
    .expect("operator codec")
}

fn alternate_profile(
    fixture: &Fixture,
    local_name: &str,
    discovery_private_key: Option<[u8; 32]>,
    discovery_signing_key: Option<[u8; 32]>,
) -> Arc<PortalTrustProfile> {
    let selector = fixture.grant.selector_for_policy();
    let endpoint_operator = portal::OperatorPolicy::new(
        fixture.operator_minted.identity_certificate_digest(),
        "operator.test",
        fixture.operator_minted.discovery_encryption_public_key(),
        fixture.operator_minted.discovery_verification_public_key(),
        vec![selector.clone()],
    )
    .expect("operator policy");
    let peer = PeerPolicy::new(
        "endpoint.test",
        fixture.endpoint_minted.identity_certificate_digest(),
        fixture.endpoint_minted.discovery_encryption_public_key(),
        fixture.endpoint_minted.discovery_verification_public_key(),
        vec![selector],
    )
    .expect("peer policy");
    let mut builder = if local_name == "endpoint.test" {
        fixture
            .endpoint_minted
            .profile_builder(local_name)
            .expect("endpoint builder")
    } else {
        fixture
            .operator_minted
            .profile_builder(local_name)
            .expect("operator builder")
    }
    .clock(Arc::new(portal::SystemClock))
    .peer_policy(peer)
    .operator_policy(endpoint_operator)
    .channel_grant(fixture.grant.clone());
    if let Some(key) = discovery_private_key {
        builder = builder
            .discovery_private_key(key)
            .expected_discovery_encryption_key(
                DiscoveryDecryptionKey::from_bytes(key).public_key(),
            );
    }
    if let Some(key) = discovery_signing_key {
        builder = builder
            .discovery_signing_key(key)
            .expected_discovery_verification_key(
                DiscoverySigningKey::from_bytes(key)
                    .verifying_key()
                    .to_bytes(),
            );
    }
    builder.build().expect("alternate profile")
}

#[test]
fn intended_recipient_and_adversarial_packets_have_no_candidate() {
    let fixture = fixture(1);
    let packet = endpoint_packet(&fixture, 0, 7, 3);
    let codec = operator_codec(&fixture);
    assert!(codec
        .decode_with_generation(BoardEndpoint::from_index(0).unwrap(), &packet)
        .expect("decode")
        .is_some());

    let wrong_recipient = alternate_profile(&fixture, "operator.test", Some([0x99; 32]), None);
    let wrong_codec = PortalChannelCodec::for_operator(
        wrong_recipient,
        fixture.grant.clone(),
        fixture.peer.clone(),
    )
    .expect("wrong recipient codec");
    assert!(wrong_codec
        .decode_with_generation(BoardEndpoint::from_index(0).unwrap(), &packet)
        .expect("wrong recipient decode")
        .is_none());

    let mut tampered = packet.as_bytes().to_vec();
    let last = tampered.len() - 1;
    tampered[last] ^= 1;
    assert!(codec
        .decode_with_generation(
            BoardEndpoint::from_index(0).unwrap(),
            &BoardPacket::new(tampered),
        )
        .expect("tampered decode")
        .is_none());

    let forged_endpoint = alternate_profile(&fixture, "endpoint.test", None, Some([0x88; 32]));
    let forged_packet = PortalChannelCodec::for_endpoint(forged_endpoint, fixture.grant.clone())
        .expect("forged endpoint codec")
        .seal(
            BoardEndpoint::from_index(0).unwrap(),
            7,
            3,
            &fixture.rendezvous,
        )
        .expect("forged packet");
    assert!(codec
        .decode_with_generation(BoardEndpoint::from_index(0).unwrap(), &forged_packet)
        .expect("forged decode")
        .is_none());
}

#[test]
fn protected_route_name_nonce_round_and_endpoint_tampering_has_no_candidate() {
    let fixture = fixture(1);
    let codec = operator_codec(&fixture);
    let endpoint = BoardEndpoint::from_index(0).unwrap();
    let packet = endpoint_packet(&fixture, 0, 7, 3);
    for (label, offset) in [
        ("route", 40usize),
        ("name", 41),
        ("nonce", 42),
        ("round", 43),
        ("signed-endpoint", 44),
    ] {
        let mut bytes = packet.as_bytes().to_vec();
        bytes[offset] ^= 1;
        assert!(
            codec
                .decode_with_generation(endpoint, &BoardPacket::new(bytes))
                .expect("tampered packet parse")
                .is_none(),
            "tampered {label} produced a candidate"
        );
    }
    assert!(codec
        .decode_with_generation(BoardEndpoint::from_index(1).unwrap(), &packet)
        .expect("wrong endpoint parse")
        .is_none());
}

#[test]
fn repeated_hpke_seals_use_fresh_encapsulation_and_decode_identically() {
    let fixture = fixture(1);
    let endpoint = BoardEndpoint::from_index(0).unwrap();
    let endpoint_codec =
        PortalChannelCodec::for_endpoint(fixture.endpoint.clone(), fixture.grant.clone())
            .expect("endpoint codec");
    let first = endpoint_codec
        .seal(endpoint, 7, 3, &fixture.rendezvous)
        .expect("first seal");
    let second = endpoint_codec
        .seal(endpoint, 7, 3, &fixture.rendezvous)
        .expect("second seal");

    assert_ne!(&first.as_bytes()[4..36], &second.as_bytes()[4..36]);
    let codec = operator_codec(&fixture);
    let first_candidate = codec
        .decode_with_generation(endpoint, &first)
        .expect("first decode")
        .expect("first candidate");
    let second_candidate = codec
        .decode_with_generation(endpoint, &second)
        .expect("second decode")
        .expect("second candidate");
    assert_eq!(first_candidate, second_candidate);

    let first_ciphertext = &first.as_bytes()[40..];
    let second_ciphertext = &second.as_bytes()[40..];
    let ciphertext_xor: Vec<u8> = first_ciphertext
        .iter()
        .zip(second_ciphertext)
        .map(|(first, second)| first ^ second)
        .collect();
    let plaintext_xor = vec![0; ciphertext_xor.len()];
    assert_ne!(ciphertext_xor, plaintext_xor);
    assert!(ciphertext_xor.iter().any(|byte| *byte != 0));
}

#[test]
fn sealed_packets_are_fixed_size_for_short_and_maximum_bootstraps() {
    let short = endpoint_packet(&fixture(1), 0, 7, 3);
    let name = maximum_server_name();
    let long_fixture = fixture_with_name(1, &name, "[2001:db8::1]:4545");
    let long = endpoint_packet(&long_fixture, 0, 7, 3);

    assert_eq!(short.as_bytes().len(), portal::BOARD_PACKET_BYTES);
    assert_eq!(long.as_bytes().len(), portal::BOARD_PACKET_BYTES);
}

#[test]
fn length_prefixed_channel_identity_binds_discovery_packets() {
    let (fixture, second_grant) = framing_fixture();
    let endpoint = BoardEndpoint::from_index(0).unwrap();
    let first_packet =
        PortalChannelCodec::for_endpoint(fixture.endpoint.clone(), fixture.grant.clone())
            .expect("first endpoint codec")
            .seal(endpoint, 7, 3, &fixture.rendezvous)
            .expect("first seal");
    let second_codec = PortalChannelCodec::for_operator(
        fixture.operator.clone(),
        second_grant,
        fixture.peer.clone(),
    )
    .expect("second operator codec");

    assert!(second_codec
        .decode_with_generation(endpoint, &first_packet)
        .expect("cross-grant decode")
        .is_none());
}

#[test]
fn packet_bounds_versions_and_trailing_bytes_are_typed() {
    let fixture = fixture(1);
    let codec = operator_codec(&fixture);
    let endpoint = BoardEndpoint::from_index(0).unwrap();
    let packet = endpoint_packet(&fixture, 0, 1, 1);

    let mut oversized = packet.as_bytes().to_vec();
    oversized.extend(std::iter::repeat_n(
        0,
        portal::BOARD_PACKET_BYTES + 1 - oversized.len(),
    ));
    assert_eq!(
        codec.decode_with_generation(endpoint, &BoardPacket::new(oversized)),
        Err(DiscoveryError::InvalidMessage)
    );
    let mut old_wire = vec![0; portal::BOARD_PACKET_BYTES];
    old_wire[..4].copy_from_slice(b"PDP1");
    assert_eq!(
        codec.decode_with_generation(endpoint, &BoardPacket::new(old_wire)),
        Err(DiscoveryError::UnsupportedVersion)
    );
    assert_eq!(
        codec.decode_with_generation(endpoint, &BoardPacket::new(vec![0x08, 0x01, 0x12, 0x00])),
        Err(DiscoveryError::InvalidMessage)
    );

    let mut trailing = packet.as_bytes().to_vec();
    trailing.push(0);
    assert_eq!(
        codec.decode_with_generation(endpoint, &BoardPacket::new(trailing)),
        Err(DiscoveryError::InvalidMessage)
    );
}

#[test]
fn discovery_error_debug_is_redacted_and_typed() {
    assert_eq!(
        format!("{:?}", DiscoveryError::InvalidMessage),
        "InvalidMessage"
    );
    assert_eq!(
        format!("{:?}", DiscoveryError::DiscoveryAuthenticationFailed),
        "DiscoveryAuthenticationFailed"
    );
}

#[test]
fn randomized_rounds_group_by_verified_plaintext_and_deduplicate() {
    let fixture = fixture(2);
    let codec = operator_codec(&fixture);
    let first = endpoint_packet(&fixture, 0, 9, 4);
    let second = endpoint_packet(&fixture, 1, 9, 5);
    let mut quorum = QuorumAccumulator::new(fixture.channel.clone(), codec).expect("quorum");

    let first_observation = quorum
        .inspect_snapshot(
            BoardEndpoint::from_index(0).unwrap(),
            [first.clone(), first],
        )
        .expect("first observation");
    assert_eq!(first_observation.authenticated_candidates(), 1);
    assert!(first_observation.block().is_none());
    let second_observation = quorum
        .inspect_snapshot(BoardEndpoint::from_index(1).unwrap(), [second])
        .expect("second observation");
    assert!(second_observation.block().is_some());
}

#[test]
fn publication_registry_enforces_collision_expiry_and_capacity() {
    let fixture = fixture(1);
    let parameters = LifecycleParameters::new(1, 1, 5, 1, 1, 0, 1, 1, 8, 1).expect("parameters");
    let profile = fixture
        .endpoint_minted
        .profile_builder("endpoint.test")
        .expect("builder")
        .clock(Arc::new(portal::SystemClock))
        .parameters(parameters)
        .peer_policy(fixture.peer.clone())
        .operator_policy(
            portal::OperatorPolicy::new(
                fixture.operator_minted.identity_certificate_digest(),
                "operator.test",
                fixture.operator_minted.discovery_encryption_public_key(),
                fixture.operator_minted.discovery_verification_public_key(),
                vec![fixture.grant.selector_for_policy()],
            )
            .expect("operator policy"),
        )
        .channel_grant(fixture.grant.clone())
        .build()
        .expect("profile");
    let registry = PublicationRegistry::new(profile);
    let start = Instant::now();
    let first = registry
        .register_at(fixture.rendezvous.clone(), fixture.grant.clone(), start)
        .expect("first publication");
    let repeated = registry
        .register_at(
            fixture.rendezvous.clone(),
            fixture.grant.clone(),
            start + std::time::Duration::from_secs(1),
        )
        .expect("repeat publication");
    assert_eq!(first.expires_at(), repeated.expires_at());

    let collision = RendezvousContext::new_with_nonce(
        "127.0.0.1:4546",
        "endpoint.test",
        fixture.rendezvous.session_nonce(),
    )
    .expect("collision bootstrap");
    assert!(matches!(
        registry.register_at(collision, fixture.grant.clone(), start),
        Err(DiscoveryError::InvalidMessage)
    ));
    assert_eq!(registry.active_len(), 1);
    let second = RendezvousContext::new_with_nonce("127.0.0.1:4547", "endpoint.test", [0x45; 32])
        .expect("second bootstrap");
    assert!(matches!(
        registry.register_at(second, fixture.grant.clone(), start),
        Err(DiscoveryError::CapacityExceeded)
    ));
    assert_eq!(registry.retire_expired_at(first.expires_at()), 1);
    assert!(matches!(
        registry.lookup_at(
            fixture.rendezvous.session_nonce().try_into().unwrap(),
            fixture.grant.operator_identity_digest(),
            first.expires_at()
        ),
        Err(DiscoveryError::PublicationInactive)
    ));
}
