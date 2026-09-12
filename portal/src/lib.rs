#![forbid(unsafe_code)]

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
