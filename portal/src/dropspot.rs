#![forbid(unsafe_code)]

use std::array;

// The standard community fixes 16 endpoint identities, 16 slots per endpoint, and a 64 KiB packet size.
pub const DROPSPOT_COMMUNITY_SIZE: usize = 16;
pub const DROPSPOT_SLOT_COUNT: usize = 16;
// The community scale rule requires quorum width to be at most one quarter of endpoint slots.
pub const MAX_QUORUM_WIDTH: usize = DROPSPOT_SLOT_COUNT / 4;
pub const DROPSPOT_PACKET_BYTES: usize = 64 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct DropspotEndpoint(u8);

impl DropspotEndpoint {
    pub fn from_index(index: usize) -> Option<Self> {
        (index < DROPSPOT_COMMUNITY_SIZE).then_some(Self(index as u8))
    }

    pub const fn index(self) -> usize {
        self.0 as usize
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DropspotCommunityProfile {
    endpoints: [DropspotEndpoint; DROPSPOT_COMMUNITY_SIZE],
}

impl DropspotCommunityProfile {
    pub const fn standard() -> Self {
        Self {
            endpoints: [
                DropspotEndpoint(0),
                DropspotEndpoint(1),
                DropspotEndpoint(2),
                DropspotEndpoint(3),
                DropspotEndpoint(4),
                DropspotEndpoint(5),
                DropspotEndpoint(6),
                DropspotEndpoint(7),
                DropspotEndpoint(8),
                DropspotEndpoint(9),
                DropspotEndpoint(10),
                DropspotEndpoint(11),
                DropspotEndpoint(12),
                DropspotEndpoint(13),
                DropspotEndpoint(14),
                DropspotEndpoint(15),
            ],
        }
    }

    pub const fn endpoints(&self) -> &[DropspotEndpoint; DROPSPOT_COMMUNITY_SIZE] {
        &self.endpoints
    }

    pub fn endpoint(&self, index: usize) -> Option<DropspotEndpoint> {
        self.endpoints.get(index).copied()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DropspotPacket(Vec<u8>);

impl DropspotPacket {
    pub fn new(bytes: impl Into<Vec<u8>>) -> Self {
        Self(bytes.into())
    }

    #[doc(hidden)]
    pub fn padded(bytes: impl AsRef<[u8]>) -> Result<Self, DropspotError> {
        let bytes = bytes.as_ref();
        if bytes.len() > DROPSPOT_PACKET_BYTES {
            return Err(DropspotError::WrongPacketSize {
                actual: bytes.len(),
                expected: DROPSPOT_PACKET_BYTES,
            });
        }
        let mut padded = vec![0; DROPSPOT_PACKET_BYTES];
        padded[..bytes.len()].copy_from_slice(bytes);
        Ok(Self(padded))
    }

    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DropspotSlotRecord {
    slot: usize,
    revision: u64,
    packet: DropspotPacket,
}

impl DropspotSlotRecord {
    pub fn new(slot: usize, revision: u64, packet: DropspotPacket) -> Result<Self, DropspotError> {
        if slot >= DROPSPOT_SLOT_COUNT {
            return Err(DropspotError::InvalidSlot { slot });
        }
        if packet.as_bytes().len() != DROPSPOT_PACKET_BYTES {
            return Err(DropspotError::WrongPacketSize {
                actual: packet.as_bytes().len(),
                expected: DROPSPOT_PACKET_BYTES,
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

    pub fn packet(&self) -> &DropspotPacket {
        &self.packet
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DropspotEndpointSnapshot {
    endpoint: DropspotEndpoint,
    slots: Vec<DropspotSlotRecord>,
}

impl DropspotEndpointSnapshot {
    pub fn new(
        endpoint: DropspotEndpoint,
        mut slots: Vec<DropspotSlotRecord>,
    ) -> Result<Self, DropspotError> {
        let mut seen = [false; DROPSPOT_SLOT_COUNT];
        for slot in &slots {
            if slot.slot >= DROPSPOT_SLOT_COUNT {
                return Err(DropspotError::InvalidSlot { slot: slot.slot });
            }
            if !seen[slot.slot] {
                seen[slot.slot] = true;
            } else {
                return Err(DropspotError::DuplicateSlot { slot: slot.slot });
            }
        }
        slots.sort_by_key(|slot| slot.slot);
        Ok(Self { endpoint, slots })
    }

    pub const fn endpoint(&self) -> DropspotEndpoint {
        self.endpoint
    }

    pub fn slots(&self) -> &[DropspotSlotRecord] {
        &self.slots
    }

    pub fn is_empty(&self) -> bool {
        self.slots.is_empty()
    }
}

pub trait SlotSelector: Send {
    fn choose_slot(&mut self) -> Result<usize, DropspotError>;
}

#[derive(Debug, Default)]
pub struct SystemSlotSelector;

impl SlotSelector for SystemSlotSelector {
    fn choose_slot(&mut self) -> Result<usize, DropspotError> {
        let mut random = [0u8; 1];
        getrandom::fill(&mut random).map_err(|_| DropspotError::RandomnessUnavailable)?;
        Ok(usize::from(random[0]) % DROPSPOT_SLOT_COUNT)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DropspotEndpointService {
    endpoint: DropspotEndpoint,
    slots: [Option<DropspotSlotRecord>; DROPSPOT_SLOT_COUNT],
    next_revision: u64,
}

impl DropspotEndpointService {
    pub fn new(endpoint: DropspotEndpoint) -> Self {
        Self {
            endpoint,
            slots: array::from_fn(|_| None),
            next_revision: 0,
        }
    }

    pub const fn endpoint(&self) -> DropspotEndpoint {
        self.endpoint
    }

    fn post_at_slot(&mut self, slot: usize, packet: DropspotPacket) -> Result<(), DropspotError> {
        if slot >= DROPSPOT_SLOT_COUNT {
            return Err(DropspotError::InvalidSlot { slot });
        }
        if packet.as_bytes().len() != DROPSPOT_PACKET_BYTES {
            return Err(DropspotError::WrongPacketSize {
                actual: packet.as_bytes().len(),
                expected: DROPSPOT_PACKET_BYTES,
            });
        }
        self.next_revision = self.next_revision.saturating_add(1);
        self.slots[slot] = Some(DropspotSlotRecord {
            slot,
            revision: self.next_revision,
            packet,
        });
        Ok(())
    }

    fn snapshot(&self) -> DropspotEndpointSnapshot {
        DropspotEndpointSnapshot {
            endpoint: self.endpoint,
            slots: self.slots.iter().filter_map(Clone::clone).collect(),
        }
    }
}

pub struct InMemoryDropspotCommunity<S = SystemSlotSelector> {
    services: [DropspotEndpointService; DROPSPOT_COMMUNITY_SIZE],
    selector: S,
}

impl InMemoryDropspotCommunity<SystemSlotSelector> {
    pub fn new() -> Self {
        Self::with_selector(SystemSlotSelector)
    }
}

impl<S: SlotSelector> InMemoryDropspotCommunity<S> {
    pub fn with_selector(selector: S) -> Self {
        let profile = DropspotCommunityProfile::standard();
        Self {
            services: array::from_fn(|index| {
                DropspotEndpointService::new(profile.endpoints()[index])
            }),
            selector,
        }
    }

    pub fn post(
        &mut self,
        endpoint: DropspotEndpoint,
        packet: DropspotPacket,
    ) -> Result<usize, DropspotError> {
        if packet.as_bytes().len() != DROPSPOT_PACKET_BYTES {
            return Err(DropspotError::WrongPacketSize {
                actual: packet.as_bytes().len(),
                expected: DROPSPOT_PACKET_BYTES,
            });
        }
        let slot = self.selector.choose_slot()?;
        self.services[endpoint.index()].post_at_slot(slot, packet)?;
        Ok(slot)
    }

    pub fn read(&self, endpoint: DropspotEndpoint) -> DropspotEndpointSnapshot {
        self.services[endpoint.index()].snapshot()
    }
}

impl Default for InMemoryDropspotCommunity<SystemSlotSelector> {
    fn default() -> Self {
        Self::new()
    }
}

pub trait DropspotCommunity: Send + 'static {
    fn post(
        &mut self,
        endpoint: DropspotEndpoint,
        packet: DropspotPacket,
    ) -> Result<usize, DropspotError>;

    fn read(&self, endpoint: DropspotEndpoint) -> DropspotEndpointSnapshot;
}

impl<S: SlotSelector + 'static> DropspotCommunity for InMemoryDropspotCommunity<S> {
    fn post(
        &mut self,
        endpoint: DropspotEndpoint,
        packet: DropspotPacket,
    ) -> Result<usize, DropspotError> {
        Self::post(self, endpoint, packet)
    }

    fn read(&self, endpoint: DropspotEndpoint) -> DropspotEndpointSnapshot {
        Self::read(self, endpoint)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DropspotError {
    EndpointMismatch { actual: usize, expected: usize },
    InvalidSlot { slot: usize },
    DuplicateSlot { slot: usize },
    WrongPacketSize { actual: usize, expected: usize },
    RandomnessUnavailable,
}

impl std::fmt::Display for DropspotError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::EndpointMismatch { actual, expected } => {
                write!(
                    formatter,
                    "dropspot endpoint {actual} does not belong to {expected}"
                )
            }
            Self::InvalidSlot { slot } => write!(formatter, "invalid dropspot slot: {slot}"),
            Self::DuplicateSlot { slot } => {
                write!(formatter, "duplicate dropspot snapshot slot: {slot}")
            }
            Self::WrongPacketSize { actual, expected } => {
                write!(
                    formatter,
                    "dropspot packet has {actual} bytes; expected {expected}"
                )
            }
            Self::RandomnessUnavailable => {
                formatter.write_str("dropspot slot randomness unavailable")
            }
        }
    }
}

impl std::error::Error for DropspotError {}

#[cfg(test)]
mod tests {
    use super::*;

    struct FixedSlotSelector(usize);

    impl SlotSelector for FixedSlotSelector {
        fn choose_slot(&mut self) -> Result<usize, DropspotError> {
            Ok(self.0)
        }
    }

    #[test]
    fn endpoint_snapshot_replaces_one_canonical_slot() {
        let endpoint = DropspotEndpoint::from_index(3).unwrap();
        let mut community = InMemoryDropspotCommunity::with_selector(FixedSlotSelector(7));

        assert!(community.read(endpoint).is_empty());
        community
            .post(endpoint, DropspotPacket::padded([1]).unwrap())
            .unwrap();
        let snapshot = community.read(endpoint);
        assert_eq!(snapshot.slots().len(), 1);
        assert_eq!(snapshot.slots()[0].slot(), 7);
        assert_eq!(snapshot.slots()[0].packet().as_bytes()[0], 1);
        assert_eq!(
            snapshot.slots()[0].packet().as_bytes().len(),
            DROPSPOT_PACKET_BYTES
        );

        community
            .post(endpoint, DropspotPacket::padded([2]).unwrap())
            .unwrap();
        let snapshot = community.read(endpoint);
        assert_eq!(snapshot.slots().len(), 1);
        assert_eq!(snapshot.slots()[0].packet().as_bytes()[0], 2);
    }

    #[test]
    fn snapshot_construction_preserves_all_slots() {
        let endpoint = DropspotEndpoint::from_index(0).unwrap();
        let snapshot = DropspotEndpointSnapshot::new(
            endpoint,
            vec![
                DropspotSlotRecord::new(2, 1, DropspotPacket::padded([1, 2, 3]).unwrap()).unwrap(),
            ],
        )
        .unwrap();

        assert_eq!(snapshot.slots().len(), 1);
        assert_eq!(snapshot.slots()[0].slot(), 2);
        assert_eq!(snapshot.slots()[0].revision(), 1);
        assert_eq!(&snapshot.slots()[0].packet().as_bytes()[..3], &[1, 2, 3]);
    }

    #[test]
    fn snapshot_construction_rejects_duplicate_slots() {
        let endpoint = DropspotEndpoint::from_index(0).unwrap();
        let error = DropspotEndpointSnapshot::new(
            endpoint,
            vec![
                DropspotSlotRecord::new(2, 1, DropspotPacket::padded([1]).unwrap()).unwrap(),
                DropspotSlotRecord::new(2, 2, DropspotPacket::padded([2]).unwrap()).unwrap(),
            ],
        )
        .unwrap_err();

        assert_eq!(error, DropspotError::DuplicateSlot { slot: 2 });
    }

    #[test]
    fn endpoints_are_fixed_and_packet_size_is_enforced() {
        assert!(DropspotEndpoint::from_index(DROPSPOT_COMMUNITY_SIZE - 1).is_some());
        assert!(DropspotEndpoint::from_index(DROPSPOT_COMMUNITY_SIZE).is_none());

        let endpoint = DropspotEndpoint::from_index(0).unwrap();
        for length in [DROPSPOT_PACKET_BYTES - 1, DROPSPOT_PACKET_BYTES + 1] {
            let mut community = InMemoryDropspotCommunity::with_selector(FixedSlotSelector(0));
            let error = community
                .post(endpoint, DropspotPacket::new(vec![0; length]))
                .unwrap_err();
            assert_eq!(
                error,
                DropspotError::WrongPacketSize {
                    actual: length,
                    expected: DROPSPOT_PACKET_BYTES,
                }
            );
        }
    }
}
