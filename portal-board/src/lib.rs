#![forbid(unsafe_code)]

use std::array;

pub const BOARD_ENDPOINT_COUNT: usize = 16;
pub const MAX_PACKET_BYTES: usize = 256 * 1024;
pub const BOARD_PATH_PREFIX: &str = "/board/v1/endpoint/";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct BoardEndpoint(u8);

impl BoardEndpoint {
    pub fn from_index(index: usize) -> Option<Self> {
        (index < BOARD_ENDPOINT_COUNT).then_some(Self(index as u8))
    }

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

    pub fn post(&mut self, packet: BoardPacket) -> Result<(), BoardError> {
        if packet.as_bytes().len() > MAX_PACKET_BYTES {
            return Err(BoardError::PacketTooLarge {
                actual: packet.as_bytes().len(),
                maximum: MAX_PACKET_BYTES,
            });
        }
        self.current = Some(packet);
        Ok(())
    }

    pub fn read(&self) -> Option<BoardPacket> {
        self.current.clone()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InMemoryBoard {
    services: [BoardEndpointService; BOARD_ENDPOINT_COUNT],
}

impl InMemoryBoard {
    pub fn new() -> Self {
        let profile = BoardProfile::standard();
        Self {
            services: array::from_fn(|index| BoardEndpointService::new(profile.endpoints()[index])),
        }
    }

    pub fn post(&mut self, endpoint: BoardEndpoint, packet: BoardPacket) -> Result<(), BoardError> {
        self.services[endpoint.index()].post(packet)
    }

    pub fn read(&self, endpoint: BoardEndpoint) -> Option<BoardPacket> {
        self.services[endpoint.index()].read()
    }
}

impl Default for InMemoryBoard {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BoardError {
    PacketTooLarge { actual: usize, maximum: usize },
}

impl std::fmt::Display for BoardError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::PacketTooLarge { actual, maximum } => {
                write!(
                    formatter,
                    "board packet has {actual} bytes; maximum is {maximum}"
                )
            }
        }
    }
}

impl std::error::Error for BoardError {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn current_value_replaces_per_endpoint() {
        let endpoint = BoardEndpoint::from_index(3).unwrap();
        let mut board = InMemoryBoard::new();

        assert_eq!(board.read(endpoint), None);
        board.post(endpoint, BoardPacket::new(vec![1])).unwrap();
        assert_eq!(board.read(endpoint), Some(BoardPacket::new(vec![1])));
        board.post(endpoint, BoardPacket::new(vec![2])).unwrap();
        assert_eq!(board.read(endpoint), Some(BoardPacket::new(vec![2])));
    }

    #[test]
    fn endpoints_are_fixed_and_packet_limit_is_enforced() {
        assert!(BoardEndpoint::from_index(BOARD_ENDPOINT_COUNT - 1).is_some());
        assert!(BoardEndpoint::from_index(BOARD_ENDPOINT_COUNT).is_none());

        let endpoint = BoardEndpoint::from_index(0).unwrap();
        let mut board = InMemoryBoard::new();
        let error = board
            .post(endpoint, BoardPacket::new(vec![0; MAX_PACKET_BYTES + 1]))
            .unwrap_err();
        assert_eq!(
            error,
            BoardError::PacketTooLarge {
                actual: MAX_PACKET_BYTES + 1,
                maximum: MAX_PACKET_BYTES,
            }
        );
    }
}
