#![forbid(unsafe_code)]

use std::convert::Infallible;

use portal::{
    BoardChannelId, BoardEndpoint, BoardEndpointService, BoardPacket, BoardProfile, BoardTransport,
    PacketCodec, ProtocolPayload, Reconstructor, BOARD_ENDPOINT_COUNT,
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

    fn read(
        &mut self,
        endpoint: BoardEndpoint,
        channel: BoardChannelId,
    ) -> Result<Option<BoardPacket>, Self::Error> {
        self.reads += 1;
        self.read_order.push(endpoint);
        if !self.available[endpoint.index()] {
            return Ok(None);
        }
        Ok(self.services[endpoint.index()].read(channel))
    }
}

#[derive(Debug, Clone, Copy)]
pub struct FixturePacketCodec {
    channel: BoardChannelId,
}

impl FixturePacketCodec {
    pub const fn new(channel: BoardChannelId) -> Self {
        Self { channel }
    }
}

impl PacketCodec for FixturePacketCodec {
    type Error = Infallible;

    fn channel(&self) -> BoardChannelId {
        self.channel
    }

    fn encode(
        &self,
        endpoint: BoardEndpoint,
        payload: &ProtocolPayload,
    ) -> Result<BoardPacket, Self::Error> {
        let mut bytes = vec![0x50, endpoint.index() as u8];
        bytes.extend_from_slice(payload.as_bytes());
        Ok(BoardPacket::new(self.channel, bytes))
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
    use std::marker::PhantomData;

    use chacha20poly1305::{
        aead::{Aead, KeyInit, Payload},
        Key, XChaCha20Poly1305, XNonce,
    };
    use portal::{
        post_all, post_all_in_order, read_all, read_all_in_order, BoardChannelId, BoardOrder,
        BoardOrderError,
    };
    use prost::Message;

    use super::*;

    #[test]
    fn serial_board_cycle_reconstructs_after_loss() {
        let profile = standard_profile();
        let mut board = FixtureBoard::standard();
        let codec = FixturePacketCodec::new(BoardChannelId::new(1));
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
        let codec = FixturePacketCodec::new(BoardChannelId::new(1));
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
        let codec = FixturePacketCodec::new(BoardChannelId::new(1));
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
        let codec = FixturePacketCodec::new(BoardChannelId::new(1));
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
            .post(
                profile.endpoints()[0],
                BoardPacket::new(BoardChannelId::new(1), vec![0xff]),
            )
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

    #[test]
    fn two_encrypted_protocols_compose_on_one_board_continuously() {
        let profile = standard_profile();
        let orders = order_matrix(&profile);
        let inventory_key = [0x11; 32];
        let repair_key = [0x22; 32];
        let mut inventory_streak = ContinuousDecryptor::new(3);
        let mut repair_streak = ContinuousDecryptor::new(3);

        for round in 0usize..3 {
            let mut board = FixtureBoard::standard();
            let inventory_writer =
                EncryptedCodec::<InventoryProtocol>::new(inventory_key, round as u64);
            let repair_writer = EncryptedCodec::<RepairProtocol>::new(repair_key, round as u64);
            let inventory_request = InventoryRequest {
                path: format!("/proc/round/{round}"),
            };
            let repair_request = RepairRequest {
                action: format!("plan-round-{round}"),
            };

            post_all_in_order(
                &mut board,
                &inventory_writer,
                &orders[round + 1],
                &payload_for(&inventory_request),
            )
            .unwrap();
            post_all_in_order(
                &mut board,
                &repair_writer,
                &orders[round + 5],
                &payload_for(&repair_request),
            )
            .unwrap();

            let inventory_read = read_all_in_order(
                &mut board,
                &inventory_writer,
                &orders[round + 9],
                FixtureReconstructor::new(),
            )
            .unwrap();
            let repair_read = read_all_in_order(
                &mut board,
                &repair_writer,
                &orders[round + 13],
                FixtureReconstructor::new(),
            )
            .unwrap();

            let inventory_message = inventory_read
                .reconstructed()
                .as_ref()
                .and_then(|payload| InventoryRequest::decode(payload.as_bytes()).ok());
            let repair_message = repair_read
                .reconstructed()
                .as_ref()
                .and_then(|payload| RepairRequest::decode(payload.as_bytes()).ok());
            inventory_streak.accept(inventory_message.is_some());
            repair_streak.accept(repair_message.is_some());
            assert_eq!(inventory_message, Some(inventory_request));
            assert_eq!(repair_message, Some(repair_request));
        }

        assert!(inventory_streak.complete());
        assert!(repair_streak.complete());

        let mut board = FixtureBoard::standard();
        let writer = EncryptedCodec::<InventoryProtocol>::new(inventory_key, 9);
        post_all(
            &mut board,
            &writer,
            &profile,
            &payload_for(&InventoryRequest {
                path: "/proc/current".to_owned(),
            }),
        )
        .unwrap();
        let wrong_reader = EncryptedCodec::<InventoryProtocol>::new([0x99; 32], 9);
        let failed_read = read_all_in_order(
            &mut board,
            &wrong_reader,
            &orders[0],
            FixtureReconstructor::new(),
        )
        .unwrap();
        let mut interrupted = ContinuousDecryptor::new(3);
        interrupted.accept(failed_read.reconstructed().is_some());
        assert!(!interrupted.complete());
    }

    trait ChannelProtocol {
        type Message: Message + Default;

        const CHANNEL: BoardChannelId;
        const DOMAIN: &'static [u8];
    }

    struct InventoryProtocol;

    impl ChannelProtocol for InventoryProtocol {
        type Message = InventoryRequest;

        const CHANNEL: BoardChannelId = BoardChannelId::new(0x1111);
        const DOMAIN: &'static [u8] = b"portal.inventory.v1";
    }

    struct RepairProtocol;

    impl ChannelProtocol for RepairProtocol {
        type Message = RepairRequest;

        const CHANNEL: BoardChannelId = BoardChannelId::new(0x2222);
        const DOMAIN: &'static [u8] = b"portal.repair.v1";
    }

    #[derive(Clone, PartialEq, Message)]
    struct InventoryRequest {
        #[prost(string, tag = "1")]
        path: String,
    }

    #[derive(Clone, PartialEq, Message)]
    struct RepairRequest {
        #[prost(string, tag = "1")]
        action: String,
    }

    fn payload_for<M: Message>(message: &M) -> ProtocolPayload {
        ProtocolPayload::new(message.encode_to_vec())
    }

    struct EncryptedCodec<P> {
        key: [u8; 32],
        epoch: u64,
        marker: PhantomData<P>,
    }

    impl<P> EncryptedCodec<P> {
        fn new(key: [u8; 32], epoch: u64) -> Self {
            Self {
                key,
                epoch,
                marker: PhantomData,
            }
        }
    }

    impl<P: ChannelProtocol> EncryptedCodec<P> {
        fn nonce(&self, endpoint: BoardEndpoint) -> [u8; 24] {
            let mut nonce = [0; 24];
            nonce[..8].copy_from_slice(&self.epoch.to_le_bytes());
            nonce[16..].copy_from_slice(&(endpoint.index() as u64).to_le_bytes());
            nonce
        }

        fn aad(&self, endpoint: BoardEndpoint) -> Vec<u8> {
            let mut aad = Vec::from(P::DOMAIN);
            aad.extend_from_slice(&P::CHANNEL.value().to_le_bytes());
            aad.push(endpoint.index() as u8);
            aad
        }
    }

    impl<P: ChannelProtocol> PacketCodec for EncryptedCodec<P> {
        type Error = String;

        fn channel(&self) -> BoardChannelId {
            P::CHANNEL
        }

        fn encode(
            &self,
            endpoint: BoardEndpoint,
            payload: &ProtocolPayload,
        ) -> Result<BoardPacket, Self::Error> {
            let cipher = XChaCha20Poly1305::new(Key::from_slice(&self.key));
            let nonce_bytes = self.nonce(endpoint);
            let aad = self.aad(endpoint);
            let ciphertext = cipher
                .encrypt(
                    XNonce::from_slice(&nonce_bytes),
                    Payload {
                        msg: payload.as_bytes(),
                        aad: &aad,
                    },
                )
                .map_err(|_| "authenticated encryption failed".to_owned())?;
            let mut packet = nonce_bytes.to_vec();
            packet.extend_from_slice(&ciphertext);
            Ok(BoardPacket::new(P::CHANNEL, packet))
        }

        fn decode(
            &self,
            endpoint: BoardEndpoint,
            packet: &BoardPacket,
        ) -> Result<Option<ProtocolPayload>, Self::Error> {
            if packet.channel() != P::CHANNEL || packet.as_bytes().len() < 24 {
                return Ok(None);
            }
            let cipher = XChaCha20Poly1305::new(Key::from_slice(&self.key));
            let aad = self.aad(endpoint);
            let plaintext = cipher
                .decrypt(
                    XNonce::from_slice(&packet.as_bytes()[..24]),
                    Payload {
                        msg: &packet.as_bytes()[24..],
                        aad: &aad,
                    },
                )
                .ok();
            Ok(plaintext.map(ProtocolPayload::new))
        }
    }

    struct ContinuousDecryptor {
        required: usize,
        streak: usize,
    }

    impl ContinuousDecryptor {
        fn new(required: usize) -> Self {
            Self {
                required,
                streak: 0,
            }
        }

        fn accept(&mut self, decrypted: bool) {
            if decrypted {
                self.streak += 1;
            } else {
                self.streak = 0;
            }
        }

        fn complete(&self) -> bool {
            self.streak >= self.required
        }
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
