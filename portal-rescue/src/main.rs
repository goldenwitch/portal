#![forbid(unsafe_code)]

use std::error::Error;

use portal::{
    post_all, read_all, BoardEndpoint, BoardMovement, BoardPacket, BoardProfile, BoardTransport,
    PacketCodec, Phase, Portal, ProtocolHint, ProtocolPayload, ProtocolProfile, Reconstructor,
    RendezvousContext, BOARD_ENDPOINT_COUNT,
};

struct RescueBoard {
    packets: [Option<BoardPacket>; BOARD_ENDPOINT_COUNT],
}

impl RescueBoard {
    fn new() -> Self {
        Self {
            packets: std::array::from_fn(|_| None),
        }
    }
}

impl BoardTransport for RescueBoard {
    type Error = std::convert::Infallible;

    fn post(&mut self, endpoint: BoardEndpoint, packet: BoardPacket) -> Result<(), Self::Error> {
        self.packets[endpoint.index()] = Some(packet);
        Ok(())
    }

    fn read(&mut self, endpoint: BoardEndpoint) -> Result<Option<BoardPacket>, Self::Error> {
        Ok(self.packets[endpoint.index()].clone())
    }
}

struct RescueCodec;

impl PacketCodec for RescueCodec {
    type Error = std::convert::Infallible;

    fn encode(
        &self,
        _endpoint: BoardEndpoint,
        payload: &ProtocolPayload,
    ) -> Result<BoardPacket, Self::Error> {
        Ok(BoardPacket::new(payload.as_bytes().to_vec()))
    }

    fn decode(
        &self,
        _endpoint: BoardEndpoint,
        packet: &BoardPacket,
    ) -> Result<Option<ProtocolPayload>, Self::Error> {
        Ok(Some(ProtocolPayload::new(packet.as_bytes().to_vec())))
    }
}

struct RescueReconstructor {
    payload: Option<ProtocolPayload>,
    consistent: bool,
}

impl Default for RescueReconstructor {
    fn default() -> Self {
        Self {
            payload: None,
            consistent: true,
        }
    }
}

impl Reconstructor for RescueReconstructor {
    type Output = Option<ProtocolPayload>;
    type Error = std::convert::Infallible;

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
        Ok(self.consistent.then_some(self.payload).flatten())
    }
}

struct RescueProfile {
    hint: ProtocolHint,
}

impl RescueProfile {
    fn new() -> Result<Self, Box<dyn Error>> {
        Ok(Self {
            hint: ProtocolHint::new("portal.rescue", "1", "grpc")?,
        })
    }
}

impl ProtocolProfile for RescueProfile {
    fn hint(&self) -> &ProtocolHint {
        &self.hint
    }
}

fn main() -> Result<(), Box<dyn Error>> {
    let board = BoardProfile::standard();
    let portal = Portal::new();
    assert_eq!(portal.phase(), Phase::Ready);

    let rendezvous = RendezvousContext::new(
        "board://pending",
        "portal-rescue",
        vec![0x52, 0x45, 0x53, 0x43, 0x55, 0x45],
    )?;
    let mut transport = RescueBoard::new();
    let codec = RescueCodec;
    let payload = ProtocolPayload::new(rendezvous.encode_board_payload());
    let posted = post_all(&mut transport, &codec, &board, &payload)
        .expect("rescue board post should be infallible");
    let report = read_all(
        &mut transport,
        &codec,
        &board,
        RescueReconstructor::default(),
    )
    .expect("rescue board read should be infallible");
    let board_payload = report
        .reconstructed()
        .as_ref()
        .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidData, "board conflict"))?;
    let reconstructed =
        RendezvousContext::decode_board_payload(board_payload.as_bytes()).map_err(|_| {
            std::io::Error::new(std::io::ErrorKind::InvalidData, "invalid board payload")
        })?;
    let session = BoardMovement::new()
        .negotiate(reconstructed)
        .begin_tunnel()
        .bind(RescueProfile::new()?);

    println!(
        "portal-rescue ready: {} posts, {} reads, phase {:?}, profile {} {}",
        posted.attempted(),
        report.reads(),
        portal.phase(),
        session.hint().identifier(),
        session.hint().version(),
    );
    Ok(())
}
