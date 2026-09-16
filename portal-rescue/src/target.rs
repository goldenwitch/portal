use std::{
    error::Error,
    fmt, fs,
    path::{Path, PathBuf},
    str::FromStr,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HandoffState {
    Prepared,
    Written,
    Verified,
    RecoveryBooted,
    VoidHandoffArmed,
    VoidFirstBoot,
    Complete,
    Failed,
}

impl HandoffState {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Prepared => "prepared",
            Self::Written => "written",
            Self::Verified => "verified",
            Self::RecoveryBooted => "recovery-booted",
            Self::VoidHandoffArmed => "void-handoff-armed",
            Self::VoidFirstBoot => "void-first-boot",
            Self::Complete => "complete",
            Self::Failed => "failed",
        }
    }
}

impl FromStr for HandoffState {
    type Err = String;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "prepared" => Ok(Self::Prepared),
            "written" => Ok(Self::Written),
            "verified" => Ok(Self::Verified),
            "recovery-booted" => Ok(Self::RecoveryBooted),
            "void-handoff-armed" => Ok(Self::VoidHandoffArmed),
            "void-first-boot" => Ok(Self::VoidFirstBoot),
            "complete" => Ok(Self::Complete),
            "failed" => Ok(Self::Failed),
            _ => Err(format!("unsupported handoff state: {value}")),
        }
    }
}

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

    pub fn write(&self, path: &Path) -> Result<(), Box<dyn Error + Send + Sync>> {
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
        write_atomic(path, contents.as_bytes())
    }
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

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TargetMetadata {
    pub target_image: PathBuf,
    pub void_image: PathBuf,
    pub void_image_bytes: u64,
    pub void_image_sha256: String,
    pub handoff_state: HandoffState,
    pub portal_package: Option<String>,
    pub portal_package_sha256: Option<String>,
    pub void_root: Option<String>,
}

impl TargetMetadata {
    pub fn write(
        &self,
        layout_manifest: &Path,
        handoff_journal: &Path,
    ) -> Result<(), Box<dyn Error + Send + Sync>> {
        let mut layout = String::new();
        layout.push_str("layout_version=portal-installed-void-layout-v1\n");
        layout.push_str(&format!("target_image={}\n", self.target_image.display()));
        layout.push_str("partition.1.name=PORTAL-ESP\n");
        layout.push_str("partition.1.role=portal-boot\n");
        layout.push_str("partition.2.name=PORTAL-RECOVERY\n");
        layout.push_str("partition.2.role=portal-journal\n");
        layout.push_str("partition.3.name=VOID\n");
        layout.push_str("partition.3.role=installed-void-root\n");
        layout.push_str(&format!("void_image={}\n", self.void_image.display()));
        layout.push_str(&format!("void_image_bytes={}\n", self.void_image_bytes));
        layout.push_str(&format!("void_image_sha256={}\n", self.void_image_sha256));
        layout.push_str(&format!("handoff_state={}\n", self.handoff_state.as_str()));
        append_optional(&mut layout, "void_root", self.void_root.as_deref());
        append_optional(
            &mut layout,
            "portal_package",
            self.portal_package.as_deref(),
        );
        append_optional(
            &mut layout,
            "portal_package_sha256",
            self.portal_package_sha256.as_deref(),
        );

        let mut journal = String::new();
        journal.push_str("journal_version=1\n");
        journal.push_str(&format!("state={}\n", self.handoff_state.as_str()));
        journal.push_str("target_layout=portal-installed-void-layout-v1\n");
        journal.push_str(&format!("void_image_bytes={}\n", self.void_image_bytes));
        journal.push_str(&format!("void_image_sha256={}\n", self.void_image_sha256));
        append_optional(&mut journal, "void_root", self.void_root.as_deref());
        append_optional(
            &mut journal,
            "portal_package",
            self.portal_package.as_deref(),
        );
        append_optional(
            &mut journal,
            "portal_package_sha256",
            self.portal_package_sha256.as_deref(),
        );

        write_atomic(layout_manifest, layout.as_bytes())?;
        write_atomic(handoff_journal, journal.as_bytes())?;
        Ok(())
    }
}

pub fn complete_journal(handoff_journal: &Path) -> Result<(), Box<dyn Error + Send + Sync>> {
    let contents = fs::read_to_string(handoff_journal)?;
    let current_state = journal_state(&contents)?;
    if current_state != HandoffState::VoidFirstBoot {
        return Err(format!(
            "cannot complete handoff from state {current_state}; expected void-first-boot"
        )
        .into());
    }

    let mut updated = String::new();
    for line in contents.lines() {
        if line.starts_with("state=") {
            updated.push_str("state=complete\n");
        } else {
            updated.push_str(line);
            updated.push('\n');
        }
    }
    write_atomic(handoff_journal, updated.as_bytes())?;
    Ok(())
}

fn journal_state(contents: &str) -> Result<HandoffState, Box<dyn Error + Send + Sync>> {
    let state = contents
        .lines()
        .find_map(|line| line.strip_prefix("state="))
        .ok_or("handoff journal has no state")?;
    state
        .parse::<HandoffState>()
        .map_err(|error: String| error.into())
}

fn append_optional(output: &mut String, key: &str, value: Option<&str>) {
    if let Some(value) = value {
        output.push_str(&format!("{key}={value}\n"));
    }
}

fn write_atomic(path: &Path, contents: &[u8]) -> Result<(), Box<dyn Error + Send + Sync>> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let temporary = path.with_extension(format!(
        "tmp-{}-{}",
        std::process::id(),
        path.extension()
            .and_then(|value| value.to_str())
            .unwrap_or("file")
    ));
    fs::write(&temporary, contents)?;
    fs::rename(temporary, path)?;
    fs::File::open(path)?.sync_all()?;
    Ok(())
}

impl fmt::Display for HandoffState {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_all_durable_handoff_states() {
        for state in [
            HandoffState::Prepared,
            HandoffState::Written,
            HandoffState::Verified,
            HandoffState::RecoveryBooted,
            HandoffState::VoidHandoffArmed,
            HandoffState::VoidFirstBoot,
            HandoffState::Complete,
            HandoffState::Failed,
        ] {
            assert_eq!(state.to_string().parse(), Ok(state));
        }
    }

    #[test]
    fn rejects_unknown_handoff_state() {
        assert!("unknown".parse::<HandoffState>().is_err());
    }

    #[test]
    fn completes_only_from_void_first_boot() {
        let path = std::env::temp_dir().join(format!(
            "portal-handoff-complete-{}.journal",
            std::process::id()
        ));
        fs::write(&path, "journal_version=1\nstate=void-first-boot\n").unwrap();

        complete_journal(&path).unwrap();

        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            "journal_version=1\nstate=complete\n"
        );
        let _ = fs::remove_file(path);
    }

    #[test]
    fn rejects_completion_from_another_state() {
        let path = std::env::temp_dir().join(format!(
            "portal-handoff-reject-complete-{}.journal",
            std::process::id()
        ));
        fs::write(&path, "journal_version=1\nstate=void-handoff-armed\n").unwrap();

        assert!(complete_journal(&path).is_err());
        let _ = fs::remove_file(path);
    }

    #[test]
    fn plans_aligned_portal_partitions_with_remaining_void_space() {
        let plan = TargetPartitionPlan::for_target_bytes(2_000_398_934_016).unwrap();

        assert_eq!(plan.partitions[0].name, "PORTAL-ESP");
        assert_eq!(plan.partitions[0].start_sector, 2048);
        assert_eq!(plan.partitions[0].end_sector, 1_050_623);
        assert_eq!(plan.partitions[1].name, "PORTAL-RECOVERY");
        assert_eq!(plan.partitions[1].start_sector, 1_050_624);
        assert_eq!(plan.partitions[1].end_sector, 1_574_911);
        assert_eq!(plan.partitions[2].name, "VOID");
        assert_eq!(plan.partitions[2].start_sector, 1_574_912);
        assert_eq!(plan.partitions[2].end_sector, plan.target_sectors - 34);
    }

    #[test]
    fn rejects_unaligned_and_too_small_targets() {
        assert!(TargetPartitionPlan::for_target_bytes(513).is_err());
        assert!(TargetPartitionPlan::for_target_bytes(1024 * 1024).is_err());
    }
}
