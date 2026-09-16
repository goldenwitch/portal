use std::{error::Error, fs, path::Path};

use sha2::{Digest, Sha256};

pub const TARGET_SECTOR_BYTES: u64 = 512;
const GPT_ALIGNMENT_SECTORS: u64 = 2048;
const GPT_FIRST_USABLE_SECTOR: u64 = 34;
const GPT_LAST_RESERVED_SECTORS: u64 = 34;
const PORTAL_ESP_SECTORS: u64 = 512 * 1024 * 1024 / TARGET_SECTOR_BYTES;
const PORTAL_RECOVERY_SECTORS: u64 = 256 * 1024 * 1024 / TARGET_SECTOR_BYTES;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TargetPartition {
    pub name: &'static str,
    pub start_sector: u64,
    pub end_sector: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TargetPartitionPlan {
    pub target_bytes: u64,
    pub target_sectors: u64,
    pub partitions: [TargetPartition; 3],
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GptWritePlan {
    pub primary: Vec<u8>,
    pub backup: Vec<u8>,
    pub backup_offset: u64,
}

impl TargetPartitionPlan {
    pub fn for_target_bytes(target_bytes: u64) -> Result<Self, Box<dyn Error + Send + Sync>> {
        if !target_bytes.is_multiple_of(TARGET_SECTOR_BYTES) {
            return Err(format!("target size is not sector-aligned: {target_bytes} bytes").into());
        }
        let target_sectors = target_bytes / TARGET_SECTOR_BYTES;
        let first = align_up(GPT_FIRST_USABLE_SECTOR, GPT_ALIGNMENT_SECTORS)?;
        let esp_end = first
            .checked_add(PORTAL_ESP_SECTORS - 1)
            .ok_or("ESP sector range overflowed")?;
        let recovery_start = align_up(
            esp_end.checked_add(1).ok_or("recovery start overflowed")?,
            GPT_ALIGNMENT_SECTORS,
        )?;
        let recovery_end = recovery_start
            .checked_add(PORTAL_RECOVERY_SECTORS - 1)
            .ok_or("recovery sector range overflowed")?;
        let void_start = align_up(
            recovery_end.checked_add(1).ok_or("VOID start overflowed")?,
            GPT_ALIGNMENT_SECTORS,
        )?;
        let last_usable = target_sectors
            .checked_sub(GPT_LAST_RESERVED_SECTORS)
            .ok_or("target is smaller than the GPT reserve")?;
        if void_start > last_usable {
            return Err("target is too small for Portal ESP, recovery, and VOID partitions".into());
        }

        Ok(Self {
            target_bytes,
            target_sectors,
            partitions: [
                TargetPartition {
                    name: "PORTAL-ESP",
                    start_sector: first,
                    end_sector: esp_end,
                },
                TargetPartition {
                    name: "PORTAL-RECOVERY",
                    start_sector: recovery_start,
                    end_sector: recovery_end,
                },
                TargetPartition {
                    name: "VOID",
                    start_sector: void_start,
                    end_sector: last_usable,
                },
            ],
        })
    }

    pub fn manifest_contents(&self) -> String {
        let mut contents = format!(
            "partition_plan=portal-gpt-layout-v1\ntarget_bytes={}\ntarget_sectors={}\n",
            self.target_bytes, self.target_sectors
        );
        for (index, partition) in self.partitions.iter().enumerate() {
            contents.push_str(&format!(
                "partition.{}.name={}\npartition.{}.start_sector={}\npartition.{}.end_sector={}\n",
                index + 1,
                partition.name,
                index + 1,
                partition.start_sector,
                index + 1,
                partition.end_sector,
            ));
        }
        contents
    }

    pub fn write(&self, path: &Path) -> Result<(), Box<dyn Error + Send + Sync>> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(path, self.manifest_contents())?;
        Ok(())
    }

    pub fn gpt_write_plan(
        &self,
        identity: &str,
    ) -> Result<GptWritePlan, Box<dyn Error + Send + Sync>> {
        let disk_guid = derived_guid(&format!("portal.disk.v1\0{identity}"));
        let partition_array = partition_array(self, identity);
        let partition_crc = crc32(&partition_array);
        let mut primary = vec![0u8; 34 * TARGET_SECTOR_BYTES as usize];
        write_protective_mbr(
            &mut primary[..TARGET_SECTOR_BYTES as usize],
            self.target_sectors,
        );
        primary[TARGET_SECTOR_BYTES as usize..2 * TARGET_SECTOR_BYTES as usize].copy_from_slice(
            &gpt_header(
                1,
                self.target_sectors - 1,
                34,
                self.target_sectors - 34,
                &disk_guid,
                2,
                partition_crc,
            ),
        );
        primary[2 * TARGET_SECTOR_BYTES as usize..].copy_from_slice(&partition_array);

        let mut backup = vec![0u8; 33 * TARGET_SECTOR_BYTES as usize];
        backup[..partition_array.len()].copy_from_slice(&partition_array);
        backup[partition_array.len()..].copy_from_slice(&gpt_header(
            self.target_sectors - 1,
            1,
            self.target_sectors - 33,
            self.target_sectors - 34,
            &disk_guid,
            self.target_sectors - 33,
            partition_crc,
        ));

        Ok(GptWritePlan {
            primary,
            backup,
            backup_offset: (self.target_sectors - 33) * TARGET_SECTOR_BYTES,
        })
    }
}

fn partition_array(plan: &TargetPartitionPlan, identity: &str) -> Vec<u8> {
    let mut array = vec![0u8; 128 * 128];
    for (index, partition) in plan.partitions.iter().enumerate() {
        let offset = index * 128;
        array[offset..offset + 16].copy_from_slice(if partition.name == "PORTAL-ESP" {
            &[
                0x28, 0x73, 0x2a, 0xc1, 0x1f, 0xf8, 0xd2, 0x11, 0xba, 0x4b, 0x00, 0xa0, 0xc9, 0x3e,
                0xc9, 0x3b,
            ]
        } else {
            &[
                0xaf, 0x3d, 0xc6, 0x0f, 0x83, 0x84, 0x72, 0x47, 0x8e, 0x79, 0x3d, 0x69, 0xd8, 0x47,
                0x7d, 0xe4,
            ]
        });
        array[offset + 16..offset + 32].copy_from_slice(&derived_guid(&format!(
            "portal.partition.v1\0{identity}\0{}",
            partition.name
        )));
        array[offset + 32..offset + 40].copy_from_slice(&partition.start_sector.to_le_bytes());
        array[offset + 40..offset + 48].copy_from_slice(&partition.end_sector.to_le_bytes());
        let name_offset = offset + 56;
        for (name_index, character) in partition.name.encode_utf16().enumerate() {
            array[name_offset + name_index * 2..name_offset + name_index * 2 + 2]
                .copy_from_slice(&character.to_le_bytes());
        }
    }
    array
}

fn gpt_header(
    current_lba: u64,
    backup_lba: u64,
    first_usable: u64,
    last_usable: u64,
    disk_guid: &[u8; 16],
    partition_lba: u64,
    partition_crc: u32,
) -> [u8; TARGET_SECTOR_BYTES as usize] {
    let mut header = [0u8; TARGET_SECTOR_BYTES as usize];
    header[..8].copy_from_slice(b"EFI PART");
    header[8..12].copy_from_slice(&0x0001_0000u32.to_le_bytes());
    header[12..16].copy_from_slice(&92u32.to_le_bytes());
    header[24..32].copy_from_slice(&current_lba.to_le_bytes());
    header[32..40].copy_from_slice(&backup_lba.to_le_bytes());
    header[40..48].copy_from_slice(&first_usable.to_le_bytes());
    header[48..56].copy_from_slice(&last_usable.to_le_bytes());
    header[56..72].copy_from_slice(disk_guid);
    header[72..80].copy_from_slice(&partition_lba.to_le_bytes());
    header[80..84].copy_from_slice(&128u32.to_le_bytes());
    header[84..88].copy_from_slice(&128u32.to_le_bytes());
    header[88..92].copy_from_slice(&partition_crc.to_le_bytes());
    let checksum = crc32(&header[..92]);
    header[16..20].copy_from_slice(&checksum.to_le_bytes());
    header
}

fn write_protective_mbr(sector: &mut [u8], total_sectors: u64) {
    sector[446 + 4] = 0xee;
    sector[446 + 8..446 + 12].copy_from_slice(&1u32.to_le_bytes());
    let protective_size = total_sectors.saturating_sub(1).min(u32::MAX as u64) as u32;
    sector[446 + 12..446 + 16].copy_from_slice(&protective_size.to_le_bytes());
    sector[510..512].copy_from_slice(&[0x55, 0xaa]);
}

fn derived_guid(seed: &str) -> [u8; 16] {
    let digest = Sha256::digest(seed.as_bytes());
    let mut guid = [0u8; 16];
    guid.copy_from_slice(&digest[..16]);
    guid[6] = (guid[6] & 0x0f) | 0x50;
    guid[8] = (guid[8] & 0x3f) | 0x80;
    guid
}

fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = u32::MAX;
    for byte in bytes {
        crc ^= u32::from(*byte);
        for _ in 0..8 {
            crc = if crc & 1 == 1 {
                (crc >> 1) ^ 0xedb8_8320
            } else {
                crc >> 1
            };
        }
    }
    !crc
}

fn align_up(value: u64, alignment: u64) -> Result<u64, Box<dyn Error + Send + Sync>> {
    let remainder = value % alignment;
    if remainder == 0 {
        Ok(value)
    } else {
        value
            .checked_add(alignment - remainder)
            .ok_or_else(|| "partition alignment overflowed".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gpt_write_plan_has_valid_primary_and_backup_shapes() {
        let plan = TargetPartitionPlan::for_target_bytes(2_000_398_934_016).unwrap();
        let gpt = plan.gpt_write_plan("CT2000E100SSD8|2533EAEDED10").unwrap();

        assert_eq!(gpt.primary.len(), 34 * 512);
        assert_eq!(gpt.backup.len(), 33 * 512);
        assert_eq!(gpt.backup_offset, (plan.target_sectors - 33) * 512);
        assert_eq!(&gpt.primary[510..512], &[0x55, 0xaa]);
        assert_eq!(&gpt.primary[512..520], b"EFI PART");
        assert_eq!(&gpt.backup[32 * 512..32 * 512 + 8], b"EFI PART");

        let mut header = [0u8; 512];
        header.copy_from_slice(&gpt.primary[512..1024]);
        let stored_crc = u32::from_le_bytes(header[16..20].try_into().unwrap());
        header[16..20].fill(0);
        assert_eq!(stored_crc, crc32(&header[..92]));
    }
}
