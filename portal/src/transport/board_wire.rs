use portal_board::{BoardEndpoint, BoardEndpointSnapshot, BoardPacket, BoardSlotRecord};
use prost::Message;

use super::BoardError;

#[derive(Clone, PartialEq, Message)]
struct SnapshotMessage {
    #[prost(message, repeated, tag = "1")]
    slots: Vec<SlotMessage>,
}

#[derive(Clone, PartialEq, Message)]
struct SlotMessage {
    #[prost(uint32, tag = "1")]
    slot: u32,
    #[prost(uint64, tag = "2")]
    revision: u64,
    #[prost(bytes, tag = "3")]
    packet: Vec<u8>,
}

pub(super) fn decode_snapshot(
    endpoint: BoardEndpoint,
    bytes: &[u8],
) -> Result<BoardEndpointSnapshot, BoardError> {
    let message = SnapshotMessage::decode(bytes)
        .map_err(|error| format!("invalid board endpoint snapshot: {error}"))?;
    let slots = message
        .slots
        .into_iter()
        .map(|slot| {
            BoardSlotRecord::new(
                usize::try_from(slot.slot)
                    .map_err(|_| "board snapshot slot index overflow".to_owned())?,
                slot.revision,
                BoardPacket::new(slot.packet),
            )
            .map_err(|error| format!("invalid board endpoint snapshot: {error}"))
        })
        .collect::<Result<Vec<_>, _>>()?;
    BoardEndpointSnapshot::new(endpoint, slots)
        .map_err(|error| format!("invalid board endpoint snapshot: {error}").into())
}
