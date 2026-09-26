#![forbid(unsafe_code)]

mod channel;
mod discovery;
mod dropspot;
mod quorum;
mod rendezvous;
mod session;
#[cfg(test)]
#[doc(hidden)]
pub mod testing;
mod time;
mod transport;
pub mod trust;
mod tunnel;

pub use channel::{ChannelError, ContinuousDecryption, PortalChannel, PORTAL_CHANNEL_KEY_LENGTH};
pub use discovery::{
    AuthenticatedDiscovery, DiscoveryError, PortalChannelCodec, Publication, PublicationHandle,
    PublicationRegistry, DISCOVERY_PACKET_BYTES,
    MAX_BOOTSTRAP_BYTES as MAX_DISCOVERY_BOOTSTRAP_BYTES,
    MAX_MESSAGE_BYTES as MAX_DISCOVERY_MESSAGE_BYTES, PDP_MAGIC,
};
pub use dropspot::{
    DropspotCommunity, DropspotCommunityProfile, DropspotEndpoint, DropspotEndpointService,
    DropspotEndpointSnapshot, DropspotError, DropspotPacket, DropspotSlotRecord,
    InMemoryDropspotCommunity, SlotSelector, SystemSlotSelector, DROPSPOT_COMMUNITY_SIZE,
    DROPSPOT_PACKET_BYTES, DROPSPOT_SLOT_COUNT, MAX_QUORUM_WIDTH,
};
pub use quorum::{
    select_contiguous_block, ContiguousBlock, QuorumAccumulator, QuorumObservation,
    RoundAssignment, RoundCandidate,
};
pub use rendezvous::{
    PacketCodec, ProtocolError, ProtocolPayload, RendezvousContext, RendezvousError,
};
pub use session::{
    PeerDiscovery, PortalSession, PortalSessionError, PortalSessionRole, PortalSessionState,
};
pub use time::{ActionValidity, ClockRole, TimeAgreementError, TimeWindow, WakeTimeAgreement};

pub use transport::{
    decode_snapshot, encode_snapshot, observed_network_restrictions, probe_dropspot_reads,
    probe_dropspot_roundtrip, DropspotAddressAttempt, DropspotAddressFamily,
    DropspotAddressOutcome, DropspotCommunityConfig, DropspotCommunityConfigError,
    DropspotDiscoveryError, DropspotNetworkRestriction, DropspotNodeIdentity,
    DropspotReadObservation, DropspotReadState, DropspotRendezvousProvider,
    DropspotRoundtripObservation, DropspotServerTarget, NoTelemetry, PortalTelemetry,
};
pub use trust::*;
pub use tunnel::{
    client_config, collect_client_body, collect_server_body, finish_server_stream,
    ClientRequestStream, IncomingPortalConnection, PortalClientSession, PortalListener,
    PortalServerRequest, PortalServerSession, ServerRequestStream, TunnelError, TunnelFailure,
    ACTION_EXPIRES_HEADER, ACTION_ID_HEADER, ACTION_NOT_BEFORE_HEADER, ACTION_SEQUENCE_HEADER,
    BOOTSTRAP_DIGEST_HEADER, DEFAULT_TIME_CLOCK_UNCERTAINTY_MILLIS, SESSION_NONCE_HEADER,
    SESSION_PROOF_HEADER, TIME_CONFIRM_PATH, TIME_ENDPOINT_RECEIVED_HEADER,
    TIME_ENDPOINT_SENT_HEADER, TIME_LIFETIME_HEADER, TIME_OPERATOR_RECEIVED_HEADER,
    TIME_OPERATOR_SENT_HEADER, TIME_PATH,
};
