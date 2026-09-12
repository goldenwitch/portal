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
    post_order: Vec<BoardEndpoint>,
    read_order: Vec<BoardEndpoint>,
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
            post_order: Vec::new(),
            read_order: Vec::new(),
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

    pub fn read_order(&self) -> &[BoardEndpoint] {
        &self.read_order
    }

    pub fn post_order(&self) -> &[BoardEndpoint] {
        &self.post_order
    }
}

impl BoardTransport for FixtureBoard {
    type Error = Infallible;

    fn post(&mut self, endpoint: BoardEndpoint, packet: BoardPacket) -> Result<(), Self::Error> {
        self.posts += 1;
        self.post_order.push(endpoint);
        if self.available[endpoint.index()] {
            self.services[endpoint.index()].post(packet);
        }
        Ok(())
    }

    fn read(&mut self, endpoint: BoardEndpoint) -> Result<Option<BoardPacket>, Self::Error> {
        self.reads += 1;
        self.read_order.push(endpoint);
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
    use portal::{
        post_all, post_all_in_order, read_all, read_all_in_order, BoardOrder, BoardOrderError,
    };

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

    #[test]
    fn writer_and_reader_order_matrix_preserves_consistent_reconstruction() {
        let profile = standard_profile();
        let codec = FixturePacketCodec;
        let payload = ProtocolPayload::new(b"wake-handshake-context".to_vec());
        let orders = order_matrix(&profile);

        for write_order in &orders {
            for read_order in &orders {
                let mut board = FixtureBoard::standard();
                post_all_in_order(&mut board, &codec, write_order, &payload).unwrap();
                for &endpoint in profile.endpoints().iter().take(4) {
                    board.drop_endpoint(endpoint);
                }

                let read =
                    read_all_in_order(&mut board, &codec, read_order, FixtureReconstructor::new())
                        .unwrap();

                assert_eq!(read.reads(), BOARD_ENDPOINT_COUNT);
                assert_eq!(read.decode_attempts(), BOARD_ENDPOINT_COUNT - 4);
                assert_eq!(read.reconstructed(), &Some(payload.clone()));
                assert_eq!(board.post_order(), write_order.endpoints());
                assert_eq!(board.read_order(), read_order.endpoints());
            }
        }
    }

    #[test]
    fn reader_order_matrix_preserves_conflict_failure() {
        let profile = standard_profile();
        let codec = FixturePacketCodec;
        let first = ProtocolPayload::new(b"first".to_vec());
        let second = ProtocolPayload::new(b"second".to_vec());

        let orders = order_matrix(&profile);
        for write_order in orders.iter().take(12) {
            for read_order in orders.iter().take(12) {
                let mut board = FixtureBoard::standard();
                post_all_in_order(&mut board, &codec, write_order, &first).unwrap();
                let conflicting = codec
                    .encode(profile.endpoints()[7], &second)
                    .expect("fixture codec cannot fail");
                board.post(profile.endpoints()[7], conflicting).unwrap();

                let read =
                    read_all_in_order(&mut board, &codec, read_order, FixtureReconstructor::new())
                        .unwrap();

                assert_eq!(read.reconstructed(), &None);
            }
        }
    }

    #[test]
    fn reader_order_matrix_preserves_empty_and_malformed_outcomes() {
        let profile = standard_profile();
        let codec = FixturePacketCodec;
        let order = order_matrix(&profile)[3];

        let mut empty_board = FixtureBoard::standard();
        let empty_read = read_all_in_order(
            &mut empty_board,
            &codec,
            &order,
            FixtureReconstructor::new(),
        )
        .unwrap();
        assert_eq!(empty_read.reconstructed(), &None);

        let mut malformed_board = FixtureBoard::standard();
        malformed_board
            .post(profile.endpoints()[0], BoardPacket::new(vec![0xff]))
            .unwrap();
        let malformed_read = read_all_in_order(
            &mut malformed_board,
            &codec,
            &order,
            FixtureReconstructor::new(),
        )
        .unwrap();
        assert_eq!(malformed_read.reconstructed(), &None);
    }

    #[test]
    fn board_order_rejects_missing_and_duplicate_endpoints() {
        let profile = standard_profile();
        let missing = &profile.endpoints()[..BOARD_ENDPOINT_COUNT - 1];
        assert!(matches!(
            BoardOrder::from_endpoints(missing),
            Err(BoardOrderError::WrongLength { .. })
        ));

        let mut duplicate = profile.endpoints().to_vec();
        duplicate[1] = duplicate[0];
        assert!(matches!(
            BoardOrder::from_endpoints(&duplicate),
            Err(BoardOrderError::DuplicateEndpoint { index: 0 })
        ));
    }

    fn order_matrix(profile: &BoardProfile) -> Vec<BoardOrder> {
        let endpoints = profile.endpoints().to_vec();
        let mut orders = Vec::new();

        orders.push(BoardOrder::from_endpoints(&endpoints).unwrap());

        let mut reverse = endpoints.clone();
        reverse.reverse();
        orders.push(BoardOrder::from_endpoints(&reverse).unwrap());

        for rotation in 1..BOARD_ENDPOINT_COUNT {
            let mut rotated = endpoints.clone();
            rotated.rotate_left(rotation);
            orders.push(BoardOrder::from_endpoints(&rotated).unwrap());
        }

        let mut odd_even = Vec::with_capacity(BOARD_ENDPOINT_COUNT);
        odd_even.extend(endpoints.iter().copied().skip(1).step_by(2));
        odd_even.extend(endpoints.iter().copied().step_by(2));
        orders.push(BoardOrder::from_endpoints(&odd_even).unwrap());

        let mut even_odd = odd_even.clone();
        even_odd.rotate_left(BOARD_ENDPOINT_COUNT / 2);
        orders.push(BoardOrder::from_endpoints(&even_odd).unwrap());

        let mut block_reversed = endpoints.clone();
        for block in block_reversed.chunks_mut(4) {
            block.reverse();
        }
        orders.push(BoardOrder::from_endpoints(&block_reversed).unwrap());

        for seed in 0..32u64 {
            let mut shuffled = endpoints.clone();
            let mut state = seed.wrapping_add(0x9e37_79b9);
            for index in (1..shuffled.len()).rev() {
                state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                let swap = (state as usize) % (index + 1);
                shuffled.swap(index, swap);
            }
            orders.push(BoardOrder::from_endpoints(&shuffled).unwrap());
        }

        orders
    }
}
