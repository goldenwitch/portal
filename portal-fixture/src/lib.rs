#![forbid(unsafe_code)]

use std::convert::Infallible;

use portal::{
    BoardEndpoint, BoardEndpointService, BoardPacket, BoardProfile, BoardTransport, PacketCodec,
    ProtocolPayload, Reconstructor, BOARD_ENDPOINT_COUNT,
};

pub struct FixtureBoard {
    services: [BoardEndpointService; BOARD_ENDPOINT_COUNT],
    available: [bool; BOARD_ENDPOINT_COUNT],
    posts: usize,
    reads: usize,
}

impl FixtureBoard {
    pub fn standard() -> Self {
        let endpoints = BoardProfile::standard();
        Self {
            services: std::array::from_fn(|index| {
                BoardEndpointService::new(endpoints.endpoints()[index])
            }),
            available: [true; BOARD_ENDPOINT_COUNT],
            posts: 0,
            reads: 0,
        }
    }

    pub fn drop_endpoint(&mut self, endpoint: BoardEndpoint) {
        self.available[endpoint.index()] = false;
    }

    pub fn posts(&self) -> usize {
        self.posts
    }

    pub fn reads(&self) -> usize {
        self.reads
    }
}

impl BoardTransport for FixtureBoard {
    type Error = Infallible;

    fn post(&mut self, endpoint: BoardEndpoint, packet: BoardPacket) -> Result<(), Self::Error> {
        self.posts += 1;
        if self.available[endpoint.index()] {
            self.services[endpoint.index()].post(packet);
        }
        Ok(())
    }

    fn read(&mut self, endpoint: BoardEndpoint) -> Result<Option<BoardPacket>, Self::Error> {
        self.reads += 1;
        if !self.available[endpoint.index()] {
            return Ok(None);
        }
        Ok(self.services[endpoint.index()].read())
    }
}

pub struct FixturePacketCodec;

impl PacketCodec for FixturePacketCodec {
    type Error = Infallible;

    fn encode(
        &self,
        endpoint: BoardEndpoint,
        payload: &ProtocolPayload,
    ) -> Result<BoardPacket, Self::Error> {
        let mut bytes = vec![0x50, endpoint.index() as u8];
        bytes.extend_from_slice(payload.as_bytes());
        Ok(BoardPacket::new(bytes))
    }

    fn decode(
        &self,
        endpoint: BoardEndpoint,
        packet: &BoardPacket,
    ) -> Result<Option<ProtocolPayload>, Self::Error> {
        let bytes = packet.as_bytes();
        if bytes.len() < 2 || bytes[0] != 0x50 || bytes[1] != endpoint.index() as u8 {
            return Ok(None);
        }
        Ok(Some(ProtocolPayload::new(bytes[2..].to_vec())))
    }
}

pub struct FixtureReconstructor {
    payload: Option<ProtocolPayload>,
    consistent: bool,
}

impl FixtureReconstructor {
    pub fn new() -> Self {
        Self {
            payload: None,
            consistent: true,
        }
    }
}

impl Default for FixtureReconstructor {
    fn default() -> Self {
        Self::new()
    }
}

impl Reconstructor for FixtureReconstructor {
    type Output = Option<ProtocolPayload>;
    type Error = Infallible;

    fn accept(
        &mut self,
        _endpoint: BoardEndpoint,
        payload: ProtocolPayload,
    ) -> Result<(), Self::Error> {
        match &self.payload {
            Some(existing) if existing != &payload => self.consistent = false,
            None => self.payload = Some(payload),
            Some(_) => {}
        }
        Ok(())
    }

    fn finish(self) -> Result<Self::Output, Self::Error> {
        if self.consistent {
            Ok(self.payload)
        } else {
            Ok(None)
        }
    }
}

pub fn standard_profile() -> BoardProfile {
    BoardProfile::standard()
}

#[cfg(test)]
mod tests {
    use portal::{post_all, read_all};

    use super::*;

    #[test]
    fn serial_board_cycle_reconstructs_after_loss() {
        let profile = standard_profile();
        let mut board = FixtureBoard::standard();
        let codec = FixturePacketCodec;
        let payload = ProtocolPayload::new(b"wake-handshake-context".to_vec());

        let posted = post_all(&mut board, &codec, &profile, &payload).unwrap();
        assert_eq!(posted.attempted(), BOARD_ENDPOINT_COUNT);
        assert_eq!(board.posts(), BOARD_ENDPOINT_COUNT);

        for &endpoint in profile.endpoints().iter().take(4) {
            board.drop_endpoint(endpoint);
        }

        let read = read_all(&mut board, &codec, &profile, FixtureReconstructor::new()).unwrap();
        assert_eq!(read.reads(), BOARD_ENDPOINT_COUNT);
        assert_eq!(read.decode_attempts(), BOARD_ENDPOINT_COUNT - 4);
        assert_eq!(read.reconstructed(), &Some(payload));
        assert_eq!(board.reads(), BOARD_ENDPOINT_COUNT);
    }
}
