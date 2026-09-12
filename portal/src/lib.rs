#![forbid(unsafe_code)]

use prost::Message;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    Operator,
    Endpoint,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    Ready,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Config {
    role: Role,
}

impl Config {
    pub const fn operator() -> Self {
        Self {
            role: Role::Operator,
        }
    }

    pub const fn endpoint() -> Self {
        Self {
            role: Role::Endpoint,
        }
    }

    pub const fn role(self) -> Role {
        self.role
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Portal {
    config: Config,
}

impl Portal {
    pub const fn new(config: Config) -> Self {
        Self { config }
    }

    pub const fn phase(self) -> Phase {
        Phase::Ready
    }

    pub const fn role(self) -> Role {
        self.config.role()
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
}

impl RescueSession {
    pub fn rendezvous(&self) -> &RendezvousContext {
        &self.rendezvous
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProtocolError {
    InvalidFrame,
    InvalidMessage,
}

#[derive(Clone, PartialEq, Message)]
pub struct PingRequest {
    #[prost(string, tag = "1")]
    message: String,
}

impl PingRequest {
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }

    pub fn message(&self) -> &str {
        &self.message
    }

    pub fn encode_grpc_frame(&self) -> Vec<u8> {
        encode_grpc_frame(self)
    }

    pub fn decode_grpc_frame(frame: &[u8]) -> Result<Self, ProtocolError> {
        decode_grpc_frame(frame)
    }
}

#[derive(Clone, PartialEq, Message)]
pub struct PingResponse {
    #[prost(string, tag = "1")]
    message: String,
}

impl PingResponse {
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }

    pub fn message(&self) -> &str {
        &self.message
    }

    pub fn encode_grpc_frame(&self) -> Vec<u8> {
        encode_grpc_frame(self)
    }

    pub fn decode_grpc_frame(frame: &[u8]) -> Result<Self, ProtocolError> {
        decode_grpc_frame(frame)
    }
}

fn encode_grpc_frame<M: Message>(message: &M) -> Vec<u8> {
    let encoded = message.encode_to_vec();
    let mut frame = Vec::with_capacity(5 + encoded.len());
    frame.push(0);
    frame.extend_from_slice(&(encoded.len() as u32).to_be_bytes());
    frame.extend_from_slice(&encoded);
    frame
}

fn decode_grpc_frame<M: Message + Default>(frame: &[u8]) -> Result<M, ProtocolError> {
    if frame.len() < 5 || frame[0] != 0 {
        return Err(ProtocolError::InvalidFrame);
    }
    let length = u32::from_be_bytes(
        frame[1..5]
            .try_into()
            .map_err(|_| ProtocolError::InvalidFrame)?,
    ) as usize;
    if frame.len() != length + 5 {
        return Err(ProtocolError::InvalidFrame);
    }
    M::decode(&frame[5..]).map_err(|_| ProtocolError::InvalidMessage)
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
        let mut service = BoardEndpointService::new(endpoint);

        assert_eq!(service.endpoint(), endpoint);
        assert_eq!(service.read(), None);

        service.post(BoardPacket::new(vec![1]));
        assert_eq!(service.read(), Some(BoardPacket::new(vec![1])));

        service.post(BoardPacket::new(vec![2]));
        assert_eq!(service.read(), Some(BoardPacket::new(vec![2])));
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
    fn ping_profile_round_trips_through_a_grpc_frame() {
        let request = PingRequest::new("hello");
        let decoded = PingRequest::decode_grpc_frame(&request.encode_grpc_frame()).unwrap();

        assert_eq!(decoded.message(), "hello");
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
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BoardPacket(Vec<u8>);

impl BoardPacket {
    pub fn new(bytes: impl Into<Vec<u8>>) -> Self {
        Self(bytes.into())
    }

    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BoardEndpointService {
    endpoint: BoardEndpoint,
    current: Option<BoardPacket>,
}

impl BoardEndpointService {
    pub const fn new(endpoint: BoardEndpoint) -> Self {
        Self {
            endpoint,
            current: None,
        }
    }

    pub const fn endpoint(&self) -> BoardEndpoint {
        self.endpoint
    }

    pub fn post(&mut self, packet: BoardPacket) {
        self.current = Some(packet);
    }

    pub fn read(&self) -> Option<BoardPacket> {
        self.current.clone()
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

    fn read(&mut self, endpoint: BoardEndpoint) -> Result<Option<BoardPacket>, Self::Error>;
}

pub trait PacketCodec {
    type Error;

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
    let mut attempted = 0;
    for &endpoint in profile.endpoints() {
        let packet = codec.encode(endpoint, payload).map_err(BoardError::Codec)?;
        transport
            .post(endpoint, packet)
            .map_err(BoardError::Transport)?;
        attempted += 1;
    }

    Ok(PostReport { attempted })
}

pub fn read_all<T, C, R>(
    transport: &mut T,
    codec: &C,
    profile: &BoardProfile,
    mut reconstructor: R,
) -> BoardReadResult<T::Error, C::Error, R::Error, R::Output>
where
    T: BoardTransport,
    C: PacketCodec,
    R: Reconstructor,
{
    let mut reads = 0;
    let mut decode_attempts = 0;

    for &endpoint in profile.endpoints() {
        reads += 1;
        let packet = transport.read(endpoint).map_err(BoardError::Transport)?;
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
