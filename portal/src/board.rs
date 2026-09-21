#![forbid(unsafe_code)]

use std::array;

// board.md §Opaque board surface fixes 16 endpoint identities, 16 slots per endpoint, and a 64 KiB packet size.
pub const BOARD_ENDPOINT_COUNT: usize = 16;
pub const BOARD_SLOT_COUNT: usize = 16;
// AGENTS.md and board.md §Scale require quorum width to be at most one quarter of board slots.
pub const MAX_QUORUM_WIDTH: usize = BOARD_SLOT_COUNT / 4;
pub const BOARD_PACKET_BYTES: usize = 64 * 1024;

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

    #[doc(hidden)]
    pub fn padded(bytes: impl AsRef<[u8]>) -> Result<Self, BoardError> {
        let bytes = bytes.as_ref();
        if bytes.len() > BOARD_PACKET_BYTES {
            return Err(BoardError::WrongPacketSize {
                actual: bytes.len(),
                expected: BOARD_PACKET_BYTES,
            });
        }
        let mut padded = vec![0; BOARD_PACKET_BYTES];
        padded[..bytes.len()].copy_from_slice(bytes);
        Ok(Self(padded))
    }

    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BoardSlotRecord {
    slot: usize,
    revision: u64,
    packet: BoardPacket,
}

impl BoardSlotRecord {
    pub fn new(slot: usize, revision: u64, packet: BoardPacket) -> Result<Self, BoardError> {
        if slot >= BOARD_SLOT_COUNT {
            return Err(BoardError::InvalidSlot { slot });
        }
        if packet.as_bytes().len() != BOARD_PACKET_BYTES {
            return Err(BoardError::WrongPacketSize {
                actual: packet.as_bytes().len(),
                expected: BOARD_PACKET_BYTES,
            });
        }
        Ok(Self {
            slot,
            revision,
            packet,
        })
    }

    pub const fn slot(&self) -> usize {
        self.slot
    }

    pub const fn revision(&self) -> u64 {
        self.revision
    }

    pub fn packet(&self) -> &BoardPacket {
        &self.packet
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BoardEndpointSnapshot {
    endpoint: BoardEndpoint,
    slots: Vec<BoardSlotRecord>,
}

impl BoardEndpointSnapshot {
    pub fn new(
        endpoint: BoardEndpoint,
        mut slots: Vec<BoardSlotRecord>,
    ) -> Result<Self, BoardError> {
        let mut seen = [false; BOARD_SLOT_COUNT];
        for slot in &slots {
            if slot.slot >= BOARD_SLOT_COUNT {
                return Err(BoardError::InvalidSlot { slot: slot.slot });
            }
            if !seen[slot.slot] {
                seen[slot.slot] = true;
            } else {
                return Err(BoardError::DuplicateSlot { slot: slot.slot });
            }
        }
        slots.sort_by_key(|slot| slot.slot);
        Ok(Self { endpoint, slots })
    }

    pub const fn endpoint(&self) -> BoardEndpoint {
        self.endpoint
    }

    pub fn slots(&self) -> &[BoardSlotRecord] {
        &self.slots
    }

    pub fn is_empty(&self) -> bool {
        self.slots.is_empty()
    }
}

pub trait SlotSelector: Send {
    fn choose_slot(&mut self) -> Result<usize, BoardError>;
}

#[derive(Debug, Default)]
pub struct SystemSlotSelector;

impl SlotSelector for SystemSlotSelector {
    fn choose_slot(&mut self) -> Result<usize, BoardError> {
        let mut random = [0u8; 1];
        getrandom::fill(&mut random).map_err(|_| BoardError::RandomnessUnavailable)?;
        Ok(usize::from(random[0]) % BOARD_SLOT_COUNT)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BoardEndpointService {
    endpoint: BoardEndpoint,
    slots: [Option<BoardSlotRecord>; BOARD_SLOT_COUNT],
    next_revision: u64,
}

impl BoardEndpointService {
    pub fn new(endpoint: BoardEndpoint) -> Self {
        Self {
            endpoint,
            slots: array::from_fn(|_| None),
            next_revision: 0,
        }
    }

    pub const fn endpoint(&self) -> BoardEndpoint {
        self.endpoint
    }

    fn post_at_slot(&mut self, slot: usize, packet: BoardPacket) -> Result<(), BoardError> {
        if slot >= BOARD_SLOT_COUNT {
            return Err(BoardError::InvalidSlot { slot });
        }
        if packet.as_bytes().len() != BOARD_PACKET_BYTES {
            return Err(BoardError::WrongPacketSize {
                actual: packet.as_bytes().len(),
                expected: BOARD_PACKET_BYTES,
            });
        }
        self.next_revision = self.next_revision.saturating_add(1);
        self.slots[slot] = Some(BoardSlotRecord {
            slot,
            revision: self.next_revision,
            packet,
        });
        Ok(())
    }

    fn snapshot(&self) -> BoardEndpointSnapshot {
        BoardEndpointSnapshot {
            endpoint: self.endpoint,
            slots: self.slots.iter().filter_map(Clone::clone).collect(),
        }
    }
}

pub struct InMemoryBoard<S = SystemSlotSelector> {
    services: [BoardEndpointService; BOARD_ENDPOINT_COUNT],
    selector: S,
}

impl InMemoryBoard<SystemSlotSelector> {
    pub fn new() -> Self {
        Self::with_selector(SystemSlotSelector)
    }
}

impl<S: SlotSelector> InMemoryBoard<S> {
    pub fn with_selector(selector: S) -> Self {
        let profile = BoardProfile::standard();
        Self {
            services: array::from_fn(|index| BoardEndpointService::new(profile.endpoints()[index])),
            selector,
        }
    }

    pub fn post(
        &mut self,
        endpoint: BoardEndpoint,
        packet: BoardPacket,
    ) -> Result<usize, BoardError> {
        if packet.as_bytes().len() != BOARD_PACKET_BYTES {
            return Err(BoardError::WrongPacketSize {
                actual: packet.as_bytes().len(),
                expected: BOARD_PACKET_BYTES,
            });
        }
        let slot = self.selector.choose_slot()?;
        self.services[endpoint.index()].post_at_slot(slot, packet)?;
        Ok(slot)
    }

    pub fn read(&self, endpoint: BoardEndpoint) -> BoardEndpointSnapshot {
        self.services[endpoint.index()].snapshot()
    }
}

impl Default for InMemoryBoard<SystemSlotSelector> {
    fn default() -> Self {
        Self::new()
    }
}

pub trait Board: Send + 'static {
    fn post(&mut self, endpoint: BoardEndpoint, packet: BoardPacket) -> Result<usize, BoardError>;

    fn read(&self, endpoint: BoardEndpoint) -> BoardEndpointSnapshot;
}

impl<S: SlotSelector + 'static> Board for InMemoryBoard<S> {
    fn post(&mut self, endpoint: BoardEndpoint, packet: BoardPacket) -> Result<usize, BoardError> {
        Self::post(self, endpoint, packet)
    }

    fn read(&self, endpoint: BoardEndpoint) -> BoardEndpointSnapshot {
        Self::read(self, endpoint)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BoardError {
    EndpointMismatch { actual: usize, expected: usize },
    InvalidSlot { slot: usize },
    DuplicateSlot { slot: usize },
    WrongPacketSize { actual: usize, expected: usize },
    RandomnessUnavailable,
}

impl std::fmt::Display for BoardError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::EndpointMismatch { actual, expected } => {
                write!(
                    formatter,
                    "board endpoint {actual} does not belong to {expected}"
                )
            }
            Self::InvalidSlot { slot } => write!(formatter, "invalid board slot: {slot}"),
            Self::DuplicateSlot { slot } => {
                write!(formatter, "duplicate board snapshot slot: {slot}")
            }
            Self::WrongPacketSize { actual, expected } => {
                write!(
                    formatter,
                    "board packet has {actual} bytes; expected {expected}"
                )
            }
            Self::RandomnessUnavailable => formatter.write_str("board slot randomness unavailable"),
        }
    }
}

impl std::error::Error for BoardError {}

#[cfg(test)]
mod tests {
    use super::*;

    struct FixedSlotSelector(usize);

    impl SlotSelector for FixedSlotSelector {
        fn choose_slot(&mut self) -> Result<usize, BoardError> {
            Ok(self.0)
        }
    }

    #[test]
    fn endpoint_snapshot_replaces_one_canonical_slot() {
        let endpoint = BoardEndpoint::from_index(3).unwrap();
        let mut board = InMemoryBoard::with_selector(FixedSlotSelector(7));

        assert!(board.read(endpoint).is_empty());
        board
            .post(endpoint, BoardPacket::padded([1]).unwrap())
            .unwrap();
        let snapshot = board.read(endpoint);
        assert_eq!(snapshot.slots().len(), 1);
        assert_eq!(snapshot.slots()[0].slot(), 7);
        assert_eq!(snapshot.slots()[0].packet().as_bytes()[0], 1);
        assert_eq!(
            snapshot.slots()[0].packet().as_bytes().len(),
            BOARD_PACKET_BYTES
        );

        board
            .post(endpoint, BoardPacket::padded([2]).unwrap())
            .unwrap();
        let snapshot = board.read(endpoint);
        assert_eq!(snapshot.slots().len(), 1);
        assert_eq!(snapshot.slots()[0].packet().as_bytes()[0], 2);
    }

    #[test]
    fn snapshot_construction_preserves_all_slots() {
        let endpoint = BoardEndpoint::from_index(0).unwrap();
        let snapshot = BoardEndpointSnapshot::new(
            endpoint,
            vec![BoardSlotRecord::new(2, 1, BoardPacket::padded([1, 2, 3]).unwrap()).unwrap()],
        )
        .unwrap();

        assert_eq!(snapshot.slots().len(), 1);
        assert_eq!(snapshot.slots()[0].slot(), 2);
        assert_eq!(snapshot.slots()[0].revision(), 1);
        assert_eq!(&snapshot.slots()[0].packet().as_bytes()[..3], &[1, 2, 3]);
    }

    #[test]
    fn snapshot_construction_rejects_duplicate_slots() {
        let endpoint = BoardEndpoint::from_index(0).unwrap();
        let error = BoardEndpointSnapshot::new(
            endpoint,
            vec![
                BoardSlotRecord::new(2, 1, BoardPacket::padded([1]).unwrap()).unwrap(),
                BoardSlotRecord::new(2, 2, BoardPacket::padded([2]).unwrap()).unwrap(),
            ],
        )
        .unwrap_err();

        assert_eq!(error, BoardError::DuplicateSlot { slot: 2 });
    }

    #[test]
    fn endpoints_are_fixed_and_packet_size_is_enforced() {
        assert!(BoardEndpoint::from_index(BOARD_ENDPOINT_COUNT - 1).is_some());
        assert!(BoardEndpoint::from_index(BOARD_ENDPOINT_COUNT).is_none());

        let endpoint = BoardEndpoint::from_index(0).unwrap();
        for length in [BOARD_PACKET_BYTES - 1, BOARD_PACKET_BYTES + 1] {
            let mut board = InMemoryBoard::with_selector(FixedSlotSelector(0));
            let error = board
                .post(endpoint, BoardPacket::new(vec![0; length]))
                .unwrap_err();
            assert_eq!(
                error,
                BoardError::WrongPacketSize {
                    actual: length,
                    expected: BOARD_PACKET_BYTES,
                }
            );
        }
    }
}
