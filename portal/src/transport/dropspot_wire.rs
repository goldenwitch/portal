use crate::{
    DropspotEndpoint, DropspotEndpointSnapshot, DropspotPacket, DropspotSlotRecord,
    DROPSPOT_PACKET_BYTES, DROPSPOT_SLOT_COUNT,
};

use super::DropspotError;

pub fn encode_snapshot(snapshot: &DropspotEndpointSnapshot) -> Vec<u8> {
    let mut encoded = Vec::new();
    encoded.push(snapshot.slots().len() as u8);
    for slot in snapshot.slots() {
        encoded.push(slot.slot() as u8);
        encoded.extend_from_slice(&slot.revision().to_le_bytes());
        let packet = slot.packet().as_bytes();
        encoded.extend_from_slice(&(packet.len() as u32).to_le_bytes());
        encoded.extend_from_slice(packet);
    }
    encoded
}

pub fn decode_snapshot(
    endpoint: DropspotEndpoint,
    bytes: &[u8],
) -> Result<DropspotEndpointSnapshot, DropspotError> {
    let mut cursor = 0;
    let slot_count = read_u8(bytes, &mut cursor)? as usize;
    if slot_count > DROPSPOT_SLOT_COUNT {
        return Err("invalid dropspot endpoint snapshot: too many slots".into());
    }
    let mut slots = Vec::with_capacity(slot_count);
    for _ in 0..slot_count {
        let slot = usize::from(read_u8(bytes, &mut cursor)?);
        let revision = read_u64(bytes, &mut cursor)?;
        let packet_length = usize::try_from(read_u32(bytes, &mut cursor)?)
            .map_err(|_| "dropspot snapshot packet length overflow".to_owned())?;
        if packet_length != DROPSPOT_PACKET_BYTES {
            return Err(crate::DropspotError::WrongPacketSize {
                actual: packet_length,
                expected: DROPSPOT_PACKET_BYTES,
            }
            .into());
        }
        let packet = read_bytes(bytes, &mut cursor, packet_length)?.to_vec();
        slots.push(
            DropspotSlotRecord::new(slot, revision, DropspotPacket::new(packet))
                .map_err(|error| format!("invalid dropspot endpoint snapshot: {error}"))?,
        );
    }
    if cursor != bytes.len() {
        return Err("invalid dropspot endpoint snapshot: trailing bytes".into());
    }
    DropspotEndpointSnapshot::new(endpoint, slots)
        .map_err(|error| format!("invalid dropspot endpoint snapshot: {error}").into())
}

fn read_u8(bytes: &[u8], cursor: &mut usize) -> Result<u8, DropspotError> {
    let value = bytes
        .get(*cursor)
        .copied()
        .ok_or_else(|| "invalid dropspot endpoint snapshot: truncated slot count".to_owned())?;
    *cursor += 1;
    Ok(value)
}

fn read_u32(bytes: &[u8], cursor: &mut usize) -> Result<u32, DropspotError> {
    let value = read_bytes(bytes, cursor, 4)?;
    Ok(u32::from_le_bytes(
        value.try_into().expect("four bytes were read"),
    ))
}

fn read_u64(bytes: &[u8], cursor: &mut usize) -> Result<u64, DropspotError> {
    let value = read_bytes(bytes, cursor, 8)?;
    Ok(u64::from_le_bytes(
        value.try_into().expect("eight bytes were read"),
    ))
}

fn read_bytes<'a>(
    bytes: &'a [u8],
    cursor: &mut usize,
    length: usize,
) -> Result<&'a [u8], DropspotError> {
    let end = cursor
        .checked_add(length)
        .ok_or_else(|| "invalid dropspot endpoint snapshot: length overflow".to_owned())?;
    let value = bytes
        .get(*cursor..end)
        .ok_or_else(|| "invalid dropspot endpoint snapshot: truncated record".to_owned())?;
    *cursor = end;
    Ok(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_raw_packet_bytes_without_message_interpretation() {
        let endpoint = DropspotEndpoint::from_index(3).unwrap();
        let mut packet = vec![0; DROPSPOT_PACKET_BYTES];
        packet[..4].copy_from_slice(&[0x00, 0xff, 0x10, 0x80]);
        let mut encoded = vec![1, 7];
        encoded.extend_from_slice(&9_u64.to_le_bytes());
        encoded.extend_from_slice(&(packet.len() as u32).to_le_bytes());
        encoded.extend_from_slice(&packet);

        let snapshot = decode_snapshot(endpoint, &encoded).unwrap();

        assert_eq!(snapshot.slots().len(), 1);
        assert_eq!(snapshot.slots()[0].slot(), 7);
        assert_eq!(snapshot.slots()[0].revision(), 9);
        assert_eq!(snapshot.slots()[0].packet().as_bytes(), packet);
    }

    #[test]
    fn rejects_snapshot_records_with_the_wrong_packet_size() {
        let endpoint = DropspotEndpoint::from_index(0).unwrap();
        let packet = [0x00, 0xff, 0x10, 0x80];
        let mut encoded = vec![1, 0];
        encoded.extend_from_slice(&1_u64.to_le_bytes());
        encoded.extend_from_slice(&(packet.len() as u32).to_le_bytes());
        encoded.extend_from_slice(&packet);

        let error = decode_snapshot(endpoint, &encoded).unwrap_err();

        assert_eq!(
            error.to_string(),
            format!(
                "dropspot packet has {} bytes; expected {}",
                packet.len(),
                DROPSPOT_PACKET_BYTES
            )
        );
    }

    #[test]
    fn rejects_trailing_snapshot_bytes() {
        let endpoint = DropspotEndpoint::from_index(0).unwrap();

        assert!(decode_snapshot(endpoint, &[0, 1]).is_err());
    }
}
