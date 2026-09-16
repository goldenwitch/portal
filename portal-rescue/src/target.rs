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
}
