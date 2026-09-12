#![forbid(unsafe_code)]

use std::collections::BTreeMap;

use prost::Message;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    Ready,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Portal;

impl Portal {
    pub const fn new() -> Self {
        Self
    }

    pub const fn phase(self) -> Phase {
        Phase::Ready
    }
}

impl Default for Portal {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RendezvousContext {
    address: String,
    server_name: String,
    certificate_der: Vec<u8>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RendezvousError {
    EmptyAddress,
    EmptyServerName,
    EmptyCertificate,
}

impl std::fmt::Display for RendezvousError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let message = match self {
            Self::EmptyAddress => "rendezvous address is empty",
            Self::EmptyServerName => "rendezvous server name is empty",
            Self::EmptyCertificate => "rendezvous certificate is empty",
        };
        formatter.write_str(message)
    }
}

impl std::error::Error for RendezvousError {}

impl RendezvousContext {
    pub fn new(
        address: impl Into<String>,
        server_name: impl Into<String>,
        certificate_der: impl Into<Vec<u8>>,
    ) -> Result<Self, RendezvousError> {
        let address = address.into();
        let server_name = server_name.into();
        let certificate_der = certificate_der.into();
        if address.is_empty() {
            return Err(RendezvousError::EmptyAddress);
        }
        if server_name.is_empty() {
            return Err(RendezvousError::EmptyServerName);
        }
        if certificate_der.is_empty() {
            return Err(RendezvousError::EmptyCertificate);
        }
        Ok(Self {
            address,
            server_name,
            certificate_der,
        })
    }

    pub fn address(&self) -> &str {
        &self.address
    }

    pub fn server_name(&self) -> &str {
        &self.server_name
    }

    pub fn certificate_der(&self) -> &[u8] {
        &self.certificate_der
    }

    pub fn encode_board_payload(&self) -> Vec<u8> {
        RendezvousAnnouncement {
            address: self.address.clone(),
            server_name: self.server_name.clone(),
            certificate_der: self.certificate_der.clone(),
        }
        .encode_to_vec()
    }

    pub fn decode_board_payload(payload: &[u8]) -> Result<Self, ProtocolError> {
        let announcement =
            RendezvousAnnouncement::decode(payload).map_err(|_| ProtocolError::InvalidMessage)?;
        Self::new(
            announcement.address,
            announcement.server_name,
            announcement.certificate_der,
        )
        .map_err(|_| ProtocolError::InvalidMessage)
    }
}

#[derive(Clone, PartialEq, Message)]
struct RendezvousAnnouncement {
    #[prost(string, tag = "1")]
    address: String,
    #[prost(string, tag = "2")]
    server_name: String,
    #[prost(bytes, tag = "3")]
    certificate_der: Vec<u8>,
}

pub trait RendezvousProvider {
    type Error;

    fn resolve(&self) -> Result<RendezvousContext, Self::Error>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BoardMovement;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WakeNegotiation {
    rendezvous: RendezvousContext,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TunnelHandshake {
    rendezvous: RendezvousContext,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RescueSession {
    rendezvous: RendezvousContext,
}

impl BoardMovement {
    pub const fn new() -> Self {
        Self
    }

    pub fn negotiate(self, rendezvous: RendezvousContext) -> WakeNegotiation {
        WakeNegotiation { rendezvous }
    }
}

impl Default for BoardMovement {
    fn default() -> Self {
        Self::new()
    }
}

impl WakeNegotiation {
    pub fn rendezvous(&self) -> &RendezvousContext {
        &self.rendezvous
    }

    pub fn begin_tunnel(self) -> TunnelHandshake {
        TunnelHandshake {
            rendezvous: self.rendezvous,
        }
    }
}

impl TunnelHandshake {
    pub fn rendezvous(&self) -> &RendezvousContext {
        &self.rendezvous
    }

    pub fn establish(self) -> RescueSession {
        RescueSession {
            rendezvous: self.rendezvous,
        }
    }

    pub fn bind<P: ProtocolProfile>(self, profile: P) -> ProtocolSession<P> {
        ProtocolSession {
            handshake: self,
            profile,
        }
    }
}

impl RescueSession {
    pub fn rendezvous(&self) -> &RendezvousContext {
        &self.rendezvous
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProtocolError {
    InvalidMessage,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProtocolHint {
    identifier: String,
    version: String,
    encoding: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProtocolHintError {
    EmptyIdentifier,
    EmptyVersion,
    EmptyEncoding,
}

impl std::fmt::Display for ProtocolHintError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let message = match self {
            Self::EmptyIdentifier => "protocol hint identifier is empty",
            Self::EmptyVersion => "protocol hint version is empty",
            Self::EmptyEncoding => "protocol hint encoding is empty",
        };
        formatter.write_str(message)
    }
}

impl std::error::Error for ProtocolHintError {}

impl ProtocolHint {
    pub fn new(
        identifier: impl Into<String>,
        version: impl Into<String>,
        encoding: impl Into<String>,
    ) -> Result<Self, ProtocolHintError> {
        let identifier = identifier.into();
        let version = version.into();
        let encoding = encoding.into();
        if identifier.is_empty() {
            return Err(ProtocolHintError::EmptyIdentifier);
        }
        if version.is_empty() {
            return Err(ProtocolHintError::EmptyVersion);
        }
        if encoding.is_empty() {
            return Err(ProtocolHintError::EmptyEncoding);
        }
        Ok(Self {
            identifier,
            version,
            encoding,
        })
    }

    pub fn identifier(&self) -> &str {
        &self.identifier
    }

    pub fn version(&self) -> &str {
        &self.version
    }

    pub fn encoding(&self) -> &str {
        &self.encoding
    }

    pub fn is_compatible_with(&self, other: &Self) -> bool {
        self == other
    }
}

pub trait ProtocolProfile {
    fn hint(&self) -> &ProtocolHint;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProtocolSession<P> {
    handshake: TunnelHandshake,
    profile: P,
}

impl<P: ProtocolProfile> ProtocolSession<P> {
    pub fn hint(&self) -> &ProtocolHint {
        self.profile.hint()
    }

    pub fn rendezvous(&self) -> &RendezvousContext {
        self.handshake.rendezvous()
    }

    pub fn profile(&self) -> &P {
        &self.profile
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rendezvous() -> RendezvousContext {
        RendezvousContext::new("127.0.0.1:4545", "localhost", vec![1, 2, 3]).unwrap()
    }

    #[test]
    fn board_endpoint_service_owns_one_replaceable_packet() {
        let profile = BoardProfile::standard();
        let endpoint = profile.endpoint(3).unwrap();
        let channel = BoardChannelId::new(1);
        let mut service = BoardEndpointService::new(endpoint);

        assert_eq!(service.endpoint(), endpoint);
        assert_eq!(service.read(channel), None);

        service.post(BoardPacket::new(channel, vec![1]));
        assert_eq!(
            service.read(channel),
            Some(BoardPacket::new(channel, vec![1]))
        );

        service.post(BoardPacket::new(channel, vec![2]));
        assert_eq!(
            service.read(channel),
            Some(BoardPacket::new(channel, vec![2]))
        );

        let other_channel = BoardChannelId::new(2);
        service.post(BoardPacket::new(other_channel, vec![9]));
        assert_eq!(
            service.read(channel),
            Some(BoardPacket::new(channel, vec![2]))
        );
        assert_eq!(
            service.read(other_channel),
            Some(BoardPacket::new(other_channel, vec![9]))
        );
    }

    #[test]
    fn board_order_rejects_an_unknown_endpoint() {
        let mut endpoints = BoardProfile::standard().endpoints().to_vec();
        endpoints[0] = BoardEndpoint(BOARD_ENDPOINT_COUNT as u8);

        assert_eq!(
            BoardOrder::from_endpoints(&endpoints),
            Err(BoardOrderError::UnknownEndpoint {
                index: BOARD_ENDPOINT_COUNT
            })
        );
    }

    #[test]
    fn rendezvous_rejects_empty_boundary_values() {
        assert_eq!(
            RendezvousContext::new("", "localhost", vec![1]),
            Err(RendezvousError::EmptyAddress)
        );
        assert_eq!(
            RendezvousContext::new("127.0.0.1:4545", "", vec![1]),
            Err(RendezvousError::EmptyServerName)
        );
        assert_eq!(
            RendezvousContext::new("127.0.0.1:4545", "localhost", Vec::new()),
            Err(RendezvousError::EmptyCertificate)
        );
    }

    #[test]
    fn protocol_phases_consume_the_previous_phase() {
        let session = BoardMovement::new()
            .negotiate(rendezvous())
            .begin_tunnel()
            .establish();

        assert_eq!(session.rendezvous().server_name(), "localhost");
    }

    #[test]
    fn protocol_hint_binds_a_compiled_profile() {
        struct TestProfile {
            hint: ProtocolHint,
        }

        impl ProtocolProfile for TestProfile {
            fn hint(&self) -> &ProtocolHint {
                &self.hint
            }
        }

        let hint = ProtocolHint::new("test.profile", "1", "test").unwrap();
        let profile = TestProfile { hint };
        let session = BoardMovement::new()
            .negotiate(rendezvous())
            .begin_tunnel()
            .bind(profile);

        assert_eq!(session.hint().identifier(), "test.profile");
        assert!(session.hint().is_compatible_with(session.hint()));
    }

    #[test]
    fn protocol_hint_rejects_empty_identity_fields() {
        assert_eq!(
            ProtocolHint::new("", "1", "grpc"),
            Err(ProtocolHintError::EmptyIdentifier)
        );
        assert_eq!(
            ProtocolHint::new("portal.ping", "", "grpc"),
            Err(ProtocolHintError::EmptyVersion)
        );
        assert_eq!(
            ProtocolHint::new("portal.ping", "1", ""),
            Err(ProtocolHintError::EmptyEncoding)
        );
    }
}

pub const BOARD_ENDPOINT_COUNT: usize = 16;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct BoardEndpoint(u8);

impl BoardEndpoint {
    pub const fn index(self) -> usize {
        self.0 as usize
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BoardProfile {
    endpoints: [BoardEndpoint; BOARD_ENDPOINT_COUNT],
}

impl BoardProfile {
    pub const fn standard() -> Self {
        Self {
            endpoints: [
                BoardEndpoint(0),
                BoardEndpoint(1),
                BoardEndpoint(2),
                BoardEndpoint(3),
                BoardEndpoint(4),
                BoardEndpoint(5),
                BoardEndpoint(6),
                BoardEndpoint(7),
                BoardEndpoint(8),
                BoardEndpoint(9),
                BoardEndpoint(10),
                BoardEndpoint(11),
                BoardEndpoint(12),
                BoardEndpoint(13),
                BoardEndpoint(14),
                BoardEndpoint(15),
            ],
        }
    }

    pub const fn endpoints(&self) -> &[BoardEndpoint; BOARD_ENDPOINT_COUNT] {
        &self.endpoints
    }

    pub fn endpoint(&self, index: usize) -> Option<BoardEndpoint> {
        self.endpoints.get(index).copied()
    }

    pub fn order(&self) -> BoardOrder {
        BoardOrder::from_endpoints(&self.endpoints).expect("standard board profile is valid")
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BoardOrder {
    endpoints: [BoardEndpoint; BOARD_ENDPOINT_COUNT],
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BoardOrderError {
    WrongLength { expected: usize, actual: usize },
    UnknownEndpoint { index: usize },
    DuplicateEndpoint { index: usize },
}

impl std::fmt::Display for BoardOrderError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::WrongLength { expected, actual } => {
                write!(
                    formatter,
                    "board order needs {expected} endpoints, got {actual}"
                )
            }
            Self::UnknownEndpoint { index } => {
                write!(formatter, "board order contains unknown endpoint {index}")
            }
            Self::DuplicateEndpoint { index } => {
                write!(formatter, "board order repeats endpoint {index}")
            }
        }
    }
}

impl std::error::Error for BoardOrderError {}

impl BoardOrder {
    pub fn standard() -> Self {
        BoardProfile::standard().order()
    }

    pub fn from_endpoints(endpoints: &[BoardEndpoint]) -> Result<Self, BoardOrderError> {
        if endpoints.len() != BOARD_ENDPOINT_COUNT {
            return Err(BoardOrderError::WrongLength {
                expected: BOARD_ENDPOINT_COUNT,
                actual: endpoints.len(),
            });
        }

        let mut seen = [false; BOARD_ENDPOINT_COUNT];
        for &endpoint in endpoints {
            let index = endpoint.index();
            if index >= BOARD_ENDPOINT_COUNT {
                return Err(BoardOrderError::UnknownEndpoint { index });
            }
            if seen[index] {
                return Err(BoardOrderError::DuplicateEndpoint { index });
            }
            seen[index] = true;
        }

        let endpoints: [BoardEndpoint; BOARD_ENDPOINT_COUNT] =
            endpoints
                .try_into()
                .map_err(|_| BoardOrderError::WrongLength {
                    expected: BOARD_ENDPOINT_COUNT,
                    actual: endpoints.len(),
                })?;
        Ok(Self { endpoints })
    }

    pub const fn endpoints(&self) -> &[BoardEndpoint; BOARD_ENDPOINT_COUNT] {
        &self.endpoints
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct BoardChannelId(u64);

impl BoardChannelId {
    pub const fn new(value: u64) -> Self {
        Self(value)
    }

    pub const fn value(self) -> u64 {
        self.0
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BoardPacket {
    channel: BoardChannelId,
    bytes: Vec<u8>,
}

impl BoardPacket {
    pub fn new(channel: BoardChannelId, bytes: impl Into<Vec<u8>>) -> Self {
        Self {
            channel,
            bytes: bytes.into(),
        }
    }

    pub const fn channel(&self) -> BoardChannelId {
        self.channel
    }

    pub fn as_bytes(&self) -> &[u8] {
        &self.bytes
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BoardEndpointService {
    endpoint: BoardEndpoint,
    current: BTreeMap<BoardChannelId, BoardPacket>,
}

impl BoardEndpointService {
    pub const fn new(endpoint: BoardEndpoint) -> Self {
        Self {
            endpoint,
            current: BTreeMap::new(),
        }
    }

    pub const fn endpoint(&self) -> BoardEndpoint {
        self.endpoint
    }

    pub fn post(&mut self, packet: BoardPacket) {
        self.current.insert(packet.channel(), packet);
    }

    pub fn read(&self, channel: BoardChannelId) -> Option<BoardPacket> {
        self.current.get(&channel).cloned()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProtocolPayload(Vec<u8>);

impl ProtocolPayload {
    pub fn new(bytes: impl Into<Vec<u8>>) -> Self {
        Self(bytes.into())
    }

    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }
}

pub trait BoardTransport {
    type Error;

    fn post(&mut self, endpoint: BoardEndpoint, packet: BoardPacket) -> Result<(), Self::Error>;

    fn read(
        &mut self,
        endpoint: BoardEndpoint,
        channel: BoardChannelId,
    ) -> Result<Option<BoardPacket>, Self::Error>;
}

pub type BoardPostFuture<'a, Error> =
    std::pin::Pin<Box<dyn std::future::Future<Output = Result<(), Error>> + Send + 'a>>;

pub type BoardReadFuture<'a, Error> = std::pin::Pin<
    Box<dyn std::future::Future<Output = Result<Option<BoardPacket>, Error>> + Send + 'a>,
>;

pub trait AsyncBoardTransport {
    type Error;

    fn post<'a>(
        &'a mut self,
        endpoint: BoardEndpoint,
        packet: BoardPacket,
    ) -> BoardPostFuture<'a, Self::Error>;

    fn read<'a>(
        &'a mut self,
        endpoint: BoardEndpoint,
        channel: BoardChannelId,
    ) -> BoardReadFuture<'a, Self::Error>;
}

pub trait PacketCodec {
    type Error;

    fn channel(&self) -> BoardChannelId;

    fn encode(
        &self,
        endpoint: BoardEndpoint,
        payload: &ProtocolPayload,
    ) -> Result<BoardPacket, Self::Error>;

    fn decode(
        &self,
        endpoint: BoardEndpoint,
        packet: &BoardPacket,
    ) -> Result<Option<ProtocolPayload>, Self::Error>;
}

pub trait Reconstructor {
    type Output;
    type Error;

    fn accept(
        &mut self,
        endpoint: BoardEndpoint,
        payload: ProtocolPayload,
    ) -> Result<(), Self::Error>;

    fn finish(self) -> Result<Self::Output, Self::Error>;
}

#[derive(Debug)]
pub enum BoardError<TransportError, CodecError, ReconstructionError> {
    Transport(TransportError),
    Codec(CodecError),
    Reconstruction(ReconstructionError),
    ChannelMismatch {
        expected: BoardChannelId,
        actual: BoardChannelId,
    },
}

pub type BoardReadResult<TransportError, CodecError, ReconstructionError, Output> =
    Result<ReadReport<Output>, BoardError<TransportError, CodecError, ReconstructionError>>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PostReport {
    attempted: usize,
}

impl PostReport {
    pub const fn attempted(self) -> usize {
        self.attempted
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct ReadReport<Output> {
    reads: usize,
    decode_attempts: usize,
    reconstructed: Output,
}

impl<Output> ReadReport<Output> {
    pub const fn reads(&self) -> usize {
        self.reads
    }

    pub const fn decode_attempts(&self) -> usize {
        self.decode_attempts
    }

    pub const fn reconstructed(&self) -> &Output {
        &self.reconstructed
    }
}

pub fn post_all<T, C>(
    transport: &mut T,
    codec: &C,
    profile: &BoardProfile,
    payload: &ProtocolPayload,
) -> Result<PostReport, BoardError<T::Error, C::Error, std::convert::Infallible>>
where
    T: BoardTransport,
    C: PacketCodec,
{
    post_all_in_order(transport, codec, &profile.order(), payload)
}

pub fn read_all<T, C, R>(
    transport: &mut T,
    codec: &C,
    profile: &BoardProfile,
    reconstructor: R,
) -> BoardReadResult<T::Error, C::Error, R::Error, R::Output>
where
    T: BoardTransport,
    C: PacketCodec,
    R: Reconstructor,
{
    read_all_in_order(transport, codec, &profile.order(), reconstructor)
}

pub fn post_all_in_order<T, C>(
    transport: &mut T,
    codec: &C,
    order: &BoardOrder,
    payload: &ProtocolPayload,
) -> Result<PostReport, BoardError<T::Error, C::Error, std::convert::Infallible>>
where
    T: BoardTransport,
    C: PacketCodec,
{
    let mut attempted = 0;
    for &endpoint in order.endpoints() {
        let packet = codec.encode(endpoint, payload).map_err(BoardError::Codec)?;
        if packet.channel() != codec.channel() {
            return Err(BoardError::ChannelMismatch {
                expected: codec.channel(),
                actual: packet.channel(),
            });
        }
        transport
            .post(endpoint, packet)
            .map_err(BoardError::Transport)?;
        attempted += 1;
    }

    Ok(PostReport { attempted })
}

pub fn read_all_in_order<T, C, R>(
    transport: &mut T,
    codec: &C,
    order: &BoardOrder,
    mut reconstructor: R,
) -> BoardReadResult<T::Error, C::Error, R::Error, R::Output>
where
    T: BoardTransport,
    C: PacketCodec,
    R: Reconstructor,
{
    let mut reads = 0;
    let mut decode_attempts = 0;
    let channel = codec.channel();

    for &endpoint in order.endpoints() {
        reads += 1;
        let packet = transport
            .read(endpoint, channel)
            .map_err(BoardError::Transport)?;
        let Some(packet) = packet else {
            continue;
        };

        decode_attempts += 1;
        let payload = codec.decode(endpoint, &packet).map_err(BoardError::Codec)?;
        let Some(payload) = payload else {
            continue;
        };

        reconstructor
            .accept(endpoint, payload)
            .map_err(BoardError::Reconstruction)?;
    }

    let reconstructed = reconstructor.finish().map_err(BoardError::Reconstruction)?;
    Ok(ReadReport {
        reads,
        decode_attempts,
        reconstructed,
    })
}

pub async fn post_all_async<T, C>(
    transport: &mut T,
    codec: &C,
    profile: &BoardProfile,
    payload: &ProtocolPayload,
) -> Result<PostReport, BoardError<T::Error, C::Error, std::convert::Infallible>>
where
    T: AsyncBoardTransport,
    C: PacketCodec,
{
    post_all_async_in_order(transport, codec, &profile.order(), payload).await
}

pub async fn post_all_async_in_order<T, C>(
    transport: &mut T,
    codec: &C,
    order: &BoardOrder,
    payload: &ProtocolPayload,
) -> Result<PostReport, BoardError<T::Error, C::Error, std::convert::Infallible>>
where
    T: AsyncBoardTransport,
    C: PacketCodec,
{
    let mut attempted = 0;
    for &endpoint in order.endpoints() {
        let packet = codec.encode(endpoint, payload).map_err(BoardError::Codec)?;
        if packet.channel() != codec.channel() {
            return Err(BoardError::ChannelMismatch {
                expected: codec.channel(),
                actual: packet.channel(),
            });
        }
        transport
            .post(endpoint, packet)
            .await
            .map_err(BoardError::Transport)?;
        attempted += 1;
    }

    Ok(PostReport { attempted })
}

pub async fn read_all_async<T, C, R>(
    transport: &mut T,
    codec: &C,
    profile: &BoardProfile,
    reconstructor: R,
) -> BoardReadResult<T::Error, C::Error, R::Error, R::Output>
where
    T: AsyncBoardTransport,
    C: PacketCodec,
    R: Reconstructor,
{
    read_all_async_in_order(transport, codec, &profile.order(), reconstructor).await
}

pub async fn read_all_async_in_order<T, C, R>(
    transport: &mut T,
    codec: &C,
    order: &BoardOrder,
    mut reconstructor: R,
) -> BoardReadResult<T::Error, C::Error, R::Error, R::Output>
where
    T: AsyncBoardTransport,
    C: PacketCodec,
    R: Reconstructor,
{
    let mut reads = 0;
    let mut decode_attempts = 0;
    let channel = codec.channel();

    for &endpoint in order.endpoints() {
        reads += 1;
        let packet = transport
            .read(endpoint, channel)
            .await
            .map_err(BoardError::Transport)?;
        let Some(packet) = packet else {
            continue;
        };

        decode_attempts += 1;
        let payload = codec.decode(endpoint, &packet).map_err(BoardError::Codec)?;
        let Some(payload) = payload else {
            continue;
        };

        reconstructor
            .accept(endpoint, payload)
            .map_err(BoardError::Reconstruction)?;
    }

    let reconstructed = reconstructor.finish().map_err(BoardError::Reconstruction)?;
    Ok(ReadReport {
        reads,
        decode_attempts,
        reconstructed,
    })
}
