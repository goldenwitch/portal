use super::*;

pub(super) fn boot_image_instruction(
    headers: &HeaderMap,
) -> Result<BootImageInstruction, Box<dyn Error + Send + Sync>> {
    BootImageInstruction::new(
        header_text(headers, BOOT_IMAGE_TARGET_HEADER)?,
        header_u64(headers, BOOT_IMAGE_BYTES_HEADER)?,
        header_text(headers, BOOT_IMAGE_SHA256_HEADER)?,
    )
    .map_err(|error| format!("invalid boot-image instruction: {error:?}").into())
}

pub(super) fn target_identity(
    headers: &HeaderMap,
) -> Result<TargetIdentity, Box<dyn Error + Send + Sync>> {
    TargetIdentity::new(
        header_text(headers, BOOT_IMAGE_TARGET_MODEL_HEADER)?,
        header_text(headers, BOOT_IMAGE_TARGET_SERIAL_HEADER)?,
        header_u64(headers, BOOT_IMAGE_TARGET_SIZE_HEADER)?,
    )
    .map_err(Into::into)
}

pub(super) fn partition_image_instruction(
    headers: &HeaderMap,
) -> Result<PartitionImageInstruction, Box<dyn Error + Send + Sync>> {
    PartitionImageInstruction::new(
        header_text(headers, PARTITION_DEVICE_HEADER)?,
        header_text(headers, PARTITION_PARENT_HEADER)?,
        header_u64(headers, BOOT_IMAGE_BYTES_HEADER)?,
        header_text(headers, BOOT_IMAGE_SHA256_HEADER)?,
    )
    .map_err(Into::into)
}

pub(super) fn validate_target_identity(
    target_path: &str,
    expected: &TargetIdentity,
) -> Result<(), Box<dyn Error + Send + Sync>> {
    let inventory = collect_target_inventory();
    if !inventory.complete() {
        return Err(
            "target inventory was incomplete during destructive-action revalidation".into(),
        );
    }
    let current = inventory
        .devices()
        .iter()
        .find(|device| device.path() == target_path)
        .ok_or_else(|| format!("target disappeared during revalidation: {target_path}"))?;
    if !current.eligible() {
        return Err(format!(
            "target is no longer eligible during revalidation: {}",
            current.reason()
        )
        .into());
    }
    if current.model() != expected.model()
        || current.serial() != expected.serial()
        || current.size_bytes() != expected.size_bytes()
    {
        return Err(format!(
            "target identity changed during revalidation: expected model={} serial={} bytes={}, found model={} serial={} bytes={}",
            expected.model(),
            expected.serial(),
            expected.size_bytes(),
            current.model(),
            current.serial(),
            current.size_bytes()
        )
        .into());
    }
    Ok(())
}

pub(super) async fn partition_target(
    target_path: &str,
    expected: &TargetIdentity,
) -> Result<(), Box<dyn Error + Send + Sync>> {
    validate_target_identity(target_path, expected)?;
    let plan = portal::TargetPartitionPlan::for_target_bytes(expected.size_bytes())?;
    let gpt = plan.gpt_write_plan(&format!("{}|{}", expected.model(), expected.serial()))?;
    let mut target = tokio_fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(target_path)
        .await?;

    target.seek(SeekFrom::Start(gpt.backup_offset)).await?;
    target.write_all(&gpt.backup).await?;
    target.sync_all().await?;
    target.seek(SeekFrom::Start(0)).await?;
    target.write_all(&gpt.primary).await?;
    target.sync_all().await?;
    let reread = tokio::process::Command::new("/bin/blockdev")
        .args(["--rereadpt", target_path])
        .status()
        .await?;
    if !reread.success() {
        return Err(format!("kernel refused to reread partition table for {target_path}").into());
    }

    let mut backup = vec![0u8; gpt.backup.len()];
    target.seek(SeekFrom::Start(gpt.backup_offset)).await?;
    target.read_exact(&mut backup).await?;
    if backup != gpt.backup {
        return Err("backup GPT readback did not match the planned bytes".into());
    }
    let mut primary = vec![0u8; gpt.primary.len()];
    target.seek(SeekFrom::Start(0)).await?;
    target.read_exact(&mut primary).await?;
    if primary != gpt.primary {
        return Err("primary GPT readback did not match the planned bytes".into());
    }
    Ok(())
}

pub(super) async fn write_partition_image<S>(
    stream: &mut h3::server::RequestStream<S, Bytes>,
    instruction: &PartitionImageInstruction,
    expected: &TargetIdentity,
) -> Result<(), Box<dyn Error + Send + Sync>>
where
    S: h3::quic::BidiStream<Bytes>,
{
    validate_target_identity(instruction.parent(), expected)?;
    validate_partition_target(instruction)?;
    let mut target_file = tokio_fs::OpenOptions::new()
        .write(true)
        .open(instruction.partition())
        .await?;
    let mut digest = Sha256::new();
    let mut received = 0u64;
    while let Some(chunk) = stream.recv_data().await? {
        let bytes = chunk.chunk();
        received = received
            .checked_add(bytes.len() as u64)
            .ok_or("partition image byte count overflowed")?;
        if received > instruction.image_bytes() {
            return Err("partition image stream exceeded its declared length".into());
        }
        digest.update(bytes);
        target_file.write_all(bytes).await?;
    }
    if received != instruction.image_bytes() {
        return Err(format!(
            "partition image stream ended at {received} bytes; expected {}",
            instruction.image_bytes()
        )
        .into());
    }
    target_file.flush().await?;
    target_file.sync_all().await?;
    let actual_digest = hex_digest(&digest.finalize());
    if actual_digest != instruction.image_sha256() {
        return Err(format!(
            "partition image digest mismatch: received {actual_digest}, expected {}",
            instruction.image_sha256()
        )
        .into());
    }
    target_file.seek(SeekFrom::Start(0)).await?;
    let mut read_digest = Sha256::new();
    let mut remaining = instruction.image_bytes();
    let mut buffer = vec![0u8; 1024 * 1024];
    while remaining > 0 {
        let count = remaining.min(buffer.len() as u64) as usize;
        target_file.read_exact(&mut buffer[..count]).await?;
        read_digest.update(&buffer[..count]);
        remaining -= count as u64;
    }
    let readback_digest = hex_digest(&read_digest.finalize());
    if readback_digest != instruction.image_sha256() {
        return Err(format!(
            "partition readback digest mismatch: received {readback_digest}, expected {}",
            instruction.image_sha256()
        )
        .into());
    }
    Ok(())
}

fn validate_partition_target(
    instruction: &PartitionImageInstruction,
) -> Result<(), Box<dyn Error + Send + Sync>> {
    let partition_name = Path::new(instruction.partition())
        .file_name()
        .and_then(|value| value.to_str())
        .ok_or("partition target has no device name")?;
    let parent_name = Path::new(instruction.parent())
        .file_name()
        .and_then(|value| value.to_str())
        .ok_or("partition parent has no device name")?;
    let partition_sysfs = Path::new("/sys/class/block").join(partition_name);
    let parent_sysfs = Path::new("/sys/class/block").join(parent_name);
    if !partition_sysfs.join("partition").is_file() {
        return Err(format!("target is not a partition: {}", instruction.partition()).into());
    }
    if !parent_sysfs.is_dir()
        || std::fs::canonicalize(&partition_sysfs)?.parent()
            != Some(std::fs::canonicalize(&parent_sysfs)?.as_path())
    {
        return Err(format!(
            "partition {} does not belong to parent {}",
            instruction.partition(),
            instruction.parent()
        )
        .into());
    }
    if target_has_mounted_children(partition_name)
        || partition_sysfs.join("holders").read_dir()?.next().is_some()
    {
        return Err(format!("partition is mounted or held: {}", instruction.partition()).into());
    }
    let sectors: u64 = fs::read_to_string(partition_sysfs.join("size"))?
        .trim()
        .parse()?;
    let capacity = sectors
        .checked_mul(512)
        .ok_or("partition capacity overflowed")?;
    if capacity < instruction.image_bytes() {
        return Err(format!(
            "partition has {capacity} bytes; image needs {}",
            instruction.image_bytes()
        )
        .into());
    }
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct TargetFacts {
    size_bytes: u64,
    removable: bool,
    mounted: bool,
    holders: bool,
    whole_disk: bool,
}

impl TargetFacts {
    fn reason(self) -> &'static str {
        if !self.whole_disk {
            "partition"
        } else if self.removable {
            "removable"
        } else if self.mounted {
            "mounted-child"
        } else if self.holders {
            "active-holder"
        } else if self.size_bytes == 0 {
            "unknown-capacity"
        } else {
            "eligible"
        }
    }

    fn eligible(self) -> bool {
        self.reason() == "eligible"
    }
}

#[cfg(any(target_os = "linux", test))]
fn target_rejection_reason(facts: TargetFacts, image_bytes: u64) -> Option<&'static str> {
    let reason = facts.reason();
    if reason != "eligible" {
        Some(reason)
    } else if facts.size_bytes < image_bytes {
        Some("undersized")
    } else {
        None
    }
}

pub(super) fn prepared_instruction_matches(
    prepared: Option<&BootImageInstruction>,
    requested: &BootImageInstruction,
) -> bool {
    prepared.is_some_and(|prepared| {
        prepared.target() == requested.target()
            && prepared.image_bytes() == requested.image_bytes()
            && prepared.image_sha256() == requested.image_sha256()
    })
}

pub(super) fn collect_target_inventory() -> TargetInventoryResponse {
    let mut devices = Vec::new();
    let mut complete = true;
    let mut source = "sysfs";
    let entries = fs::read_dir("/sys/class/block").or_else(|_| fs::read_dir("/sys/block"));
    let entries = match entries {
        Ok(entries) => entries,
        Err(_) => {
            complete = false;
            source = "proc-partitions";
            return TargetInventoryResponse::new(source, complete, proc_partition_inventory());
        }
    };

    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let sysfs = entry.path();
        let whole_disk = !sysfs.join("partition").exists();
        let size_bytes = read_sector_size(&sysfs).unwrap_or_else(|| {
            complete = false;
            0
        });
        let removable = read_trimmed(&sysfs.join("removable")).is_some_and(|value| value == "1");
        let mounted = target_has_mounted_children(&name);
        let holders = sysfs
            .join("holders")
            .read_dir()
            .map(|mut entries| entries.next().is_some())
            .unwrap_or(false);
        let model = read_trimmed(&sysfs.join("device/model")).unwrap_or_default();
        let serial = read_trimmed(&sysfs.join("device/serial")).unwrap_or_default();
        let facts = TargetFacts {
            size_bytes,
            removable,
            mounted,
            holders,
            whole_disk,
        };
        let eligible = facts.eligible();
        let reason = facts.reason();
        devices.push(TargetDevice::new(
            format!("/dev/{name}"),
            model,
            serial,
            size_bytes,
            removable,
            mounted,
            holders,
            whole_disk,
            eligible,
            reason,
        ));
    }
    devices.sort_unstable_by(|left, right| left.path().cmp(right.path()));
    TargetInventoryResponse::new(source, complete, devices)
}

fn proc_partition_inventory() -> Vec<TargetDevice> {
    let Ok(contents) = fs::read_to_string("/proc/partitions") else {
        return Vec::new();
    };
    let mut devices = Vec::new();
    for line in contents.lines().skip(2) {
        let fields = line.split_whitespace().collect::<Vec<_>>();
        if fields.len() != 4 {
            continue;
        }
        let name = fields[3];
        let whole_disk = !looks_like_partition(name);
        let size_bytes = fields[2]
            .parse::<u64>()
            .ok()
            .and_then(|sectors| sectors.checked_mul(1024))
            .unwrap_or(0);
        devices.push(TargetDevice::new(
            format!("/dev/{name}"),
            String::new(),
            String::new(),
            size_bytes,
            false,
            target_has_mounted_children(name),
            false,
            whole_disk,
            false,
            "sysfs-unavailable",
        ));
    }
    devices
}

fn read_trimmed(path: &Path) -> Option<String> {
    fs::read_to_string(path)
        .ok()
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
}

fn read_sector_size(sysfs: &Path) -> Option<u64> {
    read_trimmed(&sysfs.join("size"))
        .and_then(|value| value.parse::<u64>().ok())
        .and_then(|sectors| sectors.checked_mul(512))
}

fn target_has_mounted_children(name: &str) -> bool {
    let prefix = format!("/dev/{name}");
    fs::read_to_string("/proc/mounts")
        .map(|mounts| {
            mounts.lines().any(|line| {
                let Some(source) = line.split_whitespace().next() else {
                    return false;
                };
                source == prefix
                    || source.strip_prefix(&prefix).is_some_and(|suffix| {
                        !suffix.is_empty()
                            && suffix
                                .chars()
                                .all(|character| character == 'p' || character.is_ascii_digit())
                    })
            })
        })
        .unwrap_or(false)
}

fn looks_like_partition(name: &str) -> bool {
    name.chars().rev().take_while(char::is_ascii_digit).count() > 0
        && (name.contains("nvme") || name.contains("mmcblk") || name.starts_with("sd"))
}

pub(super) fn schedule_reboot() {
    if std::env::var("PORTAL_REBOOT_PROOF_ONLY").as_deref() != Ok("1") {
        #[cfg(target_os = "linux")]
        tokio::spawn(async {
            tokio::time::sleep(std::time::Duration::from_millis(250)).await;
            let _ = tokio::process::Command::new("/bin/reboot")
                .arg("-f")
                .status()
                .await;
        });
    }
}

pub(super) async fn write_boot_image<S>(
    stream: &mut h3::server::RequestStream<S, Bytes>,
    instruction: &BootImageInstruction,
) -> Result<(), Box<dyn Error + Send + Sync>>
where
    S: h3::quic::BidiStream<Bytes>,
{
    let target = validate_boot_target(instruction)?;
    let mut target_file = tokio_fs::OpenOptions::new()
        .write(true)
        .open(target)
        .await?;
    let mut digest = Sha256::new();
    let mut received = 0u64;

    println!(
        "PORTAL_BOOT_IMAGE_WRITE=begin target={} bytes={} sha256={}",
        instruction.target(),
        instruction.image_bytes(),
        instruction.image_sha256()
    );
    while let Some(chunk) = stream.recv_data().await? {
        let bytes = chunk.chunk();
        received = received
            .checked_add(bytes.len() as u64)
            .ok_or("boot-image byte count overflowed")?;
        if received > instruction.image_bytes() {
            return Err("boot-image stream exceeded its declared length".into());
        }
        digest.update(bytes);
        target_file.write_all(bytes).await?;
    }
    if received != instruction.image_bytes() {
        return Err(format!(
            "boot-image stream ended at {received} bytes; expected {}",
            instruction.image_bytes()
        )
        .into());
    }
    target_file.flush().await?;
    target_file.sync_all().await?;
    let actual_digest = hex_digest(&digest.finalize());
    if actual_digest != instruction.image_sha256() {
        return Err(format!(
            "boot-image digest mismatch: received {actual_digest}, expected {}",
            instruction.image_sha256()
        )
        .into());
    }
    Ok(())
}

pub(super) fn validate_boot_target(
    instruction: &BootImageInstruction,
) -> Result<PathBuf, Box<dyn Error + Send + Sync>> {
    let target = PathBuf::from(instruction.target());

    #[cfg(target_os = "linux")]
    {
        let name = target
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or("boot-image target has no device name")?;
        let sysfs = Path::new("/sys/class/block").join(name);
        if !sysfs.is_dir() {
            return Err(format!("boot-image target is not a block device: {target:?}").into());
        }
        let removable = fs::read_to_string(sysfs.join("removable"))?.trim() != "0";
        let holders = fs::read_dir(sysfs.join("holders"))?.next().is_some();
        let mounted = target_has_mounted_children(name);
        let sectors: u64 = fs::read_to_string(sysfs.join("size"))?.trim().parse()?;
        let capacity = sectors
            .checked_mul(512)
            .ok_or("boot-image target capacity overflowed")?;
        let facts = TargetFacts {
            size_bytes: capacity,
            removable,
            mounted,
            holders,
            whole_disk: !sysfs.join("partition").exists(),
        };
        if let Some(reason) = target_rejection_reason(facts, instruction.image_bytes()) {
            let message = match reason {
                "partition" => format!("boot-image target must be a whole disk: {target:?}"),
                "removable" => format!("refusing removable boot-image target: {target:?}"),
                "mounted-child" => {
                    format!("boot-image target has mounted children: {target:?}")
                }
                "active-holder" => {
                    format!("boot-image target has active holders: {target:?}")
                }
                "unknown-capacity" => {
                    format!("boot-image target has unknown capacity: {target:?}")
                }
                "undersized" => format!(
                    "boot-image target has {capacity} bytes; image needs {}",
                    instruction.image_bytes()
                ),
                _ => unreachable!(),
            };
            return Err(message.into());
        }
    }

    #[cfg(not(target_os = "linux"))]
    {
        let metadata = fs::metadata(&target)?;
        if !metadata.is_file() || metadata.len() < instruction.image_bytes() {
            return Err(format!("boot-image test target is too small: {target:?}").into());
        }
    }

    Ok(target)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn facts(
        size_bytes: u64,
        removable: bool,
        mounted: bool,
        holders: bool,
        whole_disk: bool,
    ) -> TargetFacts {
        TargetFacts {
            size_bytes,
            removable,
            mounted,
            holders,
            whole_disk,
        }
    }

    #[test]
    fn target_facts_classify_safety_reasons() {
        let cases = [
            (facts(1024, false, false, false, false), "partition"),
            (facts(1024, true, false, false, true), "removable"),
            (facts(1024, false, true, false, true), "mounted-child"),
            (facts(1024, false, false, true, true), "active-holder"),
            (facts(0, false, false, false, true), "unknown-capacity"),
            (facts(1024, false, false, false, true), "eligible"),
        ];
        for (facts, expected) in cases {
            assert_eq!(facts.reason(), expected);
            assert_eq!(facts.eligible(), expected == "eligible");
        }
    }

    #[test]
    fn target_facts_reject_an_undersized_image() {
        assert_eq!(
            target_rejection_reason(facts(1024, false, false, false, true), 1025),
            Some("undersized")
        );
        assert_eq!(
            target_rejection_reason(facts(1024, false, false, false, true), 1024),
            None
        );
    }

    #[test]
    fn missing_target_is_rejected_before_writing() {
        let instruction = BootImageInstruction::new(
            "/dev/portal-admin-test-does-not-exist",
            1024,
            "00".repeat(32),
        )
        .unwrap();
        assert!(validate_boot_target(&instruction).is_err());
    }

    #[test]
    fn prepared_instruction_requires_matching_session_state() {
        let prepared = BootImageInstruction::new("/dev/vda", 1024, "11".repeat(32)).unwrap();
        let same = BootImageInstruction::new("/dev/vda", 1024, "11".repeat(32)).unwrap();
        let different_target =
            BootImageInstruction::new("/dev/vdb", 1024, "11".repeat(32)).unwrap();
        let different_length =
            BootImageInstruction::new("/dev/vda", 2048, "11".repeat(32)).unwrap();
        let different_digest =
            BootImageInstruction::new("/dev/vda", 1024, "22".repeat(32)).unwrap();

        assert!(!prepared_instruction_matches(None, &same));
        assert!(prepared_instruction_matches(Some(&prepared), &same));
        assert!(!prepared_instruction_matches(
            Some(&prepared),
            &different_target
        ));
        assert!(!prepared_instruction_matches(
            Some(&prepared),
            &different_length
        ));
        assert!(!prepared_instruction_matches(
            Some(&prepared),
            &different_digest
        ));
    }
}
