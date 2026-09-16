use std::{
    error::Error,
    fs::{self, File},
    io::Read,
    path::{Path, PathBuf},
    process::Command,
};

use sha2::{Digest, Sha256};

pub struct PackageAgentOptions {
    pub void_image: PathBuf,
    pub endpoint_binary: PathBuf,
    pub target_binary: PathBuf,
    pub composition: PathBuf,
    pub board_certificate: Option<PathBuf>,
    pub agent_announce: Option<String>,
    pub output_directory: PathBuf,
    pub work_directory: Option<PathBuf>,
    pub package_name: String,
    pub package_version: String,
}

pub fn build_agent(options: PackageAgentOptions) -> Result<(), Box<dyn Error + Send + Sync>> {
    require_file(&options.void_image)?;
    require_file(&options.endpoint_binary)?;
    require_file(&options.target_binary)?;
    require_file(&options.composition.join("composition.json"))?;
    require_file(&options.composition.join("composition.sha256"))?;
    if let Some(path) = &options.board_certificate {
        require_file(path)?;
    }
    if options.output_directory.exists() {
        return Err(format!(
            "package output already exists: {}",
            options.output_directory.display()
        )
        .into());
    }

    let work_directory = options.work_directory.clone().unwrap_or_else(|| {
        std::env::temp_dir().join(format!("portal-void-package-{}", std::process::id()))
    });
    if work_directory.exists() {
        return Err(format!(
            "package work directory already exists: {}",
            work_directory.display()
        )
        .into());
    }
    fs::create_dir_all(&options.output_directory)?;
    fs::create_dir_all(&work_directory)?;
    let result = build_agent_in_work_directory(&options, &work_directory);
    let cleanup_result = fs::remove_dir_all(&work_directory);
    result?;
    cleanup_result?;
    Ok(())
}

fn build_agent_in_work_directory(
    options: &PackageAgentOptions,
    work_directory: &Path,
) -> Result<(), Box<dyn Error + Send + Sync>> {
    let iso_mount = work_directory.join("iso");
    let squash_directory = work_directory.join("squash");
    let void_root = work_directory.join("root");
    let stage = work_directory.join("stage");
    let output = work_directory.join("out");
    for path in [&iso_mount, &squash_directory, &void_root, &stage, &output] {
        fs::create_dir_all(path)?;
    }

    let _iso_mount = MountGuard::mount(
        "mount",
        &["-o", "loop,ro", "-t", "iso9660"],
        &options.void_image,
        &iso_mount,
    )?;
    run_command(
        Command::new("unsquashfs")
            .arg("-d")
            .arg(&squash_directory)
            .arg(iso_mount.join("LiveOS/squashfs.img")),
    )?;
    let _root_mount = MountGuard::mount(
        "mount",
        &["-o", "loop,ro", "-t", "ext3"],
        &squash_directory.join("LiveOS/ext3fs.img"),
        &void_root,
    )?;

    stage_package_files(options, &stage)?;
    let _stage_mount = MountGuard::bind(work_directory, &void_root.join("tmp"))?;
    run_chroot(
        &void_root,
        format!(
            "cd /tmp/out && xbps-create -A x86_64 -n '{}-{}' -s 'Portal first-boot rescue agent' /tmp/stage",
            options.package_name, options.package_version
        ),
    )?;
    run_chroot(
        &void_root,
        "cd /tmp/out && xbps-rindex -a ./*.xbps".to_owned(),
    )?;

    let package_file = output.join(format!(
        "{}-{}.x86_64.xbps",
        options.package_name, options.package_version
    ));
    for entry in fs::read_dir(&output)? {
        let entry = entry?;
        let source = entry.path();
        if source.is_file() {
            fs::copy(&source, options.output_directory.join(entry.file_name()))?;
        }
    }
    let package_output = options.output_directory.join(
        package_file
            .file_name()
            .ok_or("generated XBPS package has no filename")?,
    );
    let package_sha256 = sha256_file(&package_output)?;
    let void_sha256 = sha256_file(&options.void_image)?;
    let composition_sha256 = fs::read_to_string(options.composition.join("composition.sha256"))?;
    let board_certificate = options
        .board_certificate
        .as_ref()
        .map(|path| path.display().to_string())
        .unwrap_or_else(|| "none".to_owned());
    let board_certificate_sha256 = options
        .board_certificate
        .as_ref()
        .map(|path| sha256_file(path))
        .transpose()?
        .unwrap_or_else(|| "none".to_owned());
    let announce = options
        .agent_announce
        .as_deref()
        .unwrap_or("guest-address-discovery");
    let manifest = format!(
        "portal_void_package_manifest=1\npackage={}-{}\npackage_sha256={}\nvoid_image={}\nvoid_image_sha256={}\ncomposition={}\ncomposition_sha256={}\nboard_certificate={}\nboard_certificate_sha256={}\nagent_announce={}\nservice=portal-agent\ncallback_state=void-first-boot\n",
        options.package_name,
        options.package_version,
        package_sha256,
        options.void_image.display(),
        void_sha256,
        options.composition.display(),
        composition_sha256,
        board_certificate,
        board_certificate_sha256,
        announce,
    );
    fs::write(
        options.output_directory.join("package-manifest.txt"),
        manifest,
    )?;
    println!(
        "portal_void_package={}",
        options
            .output_directory
            .join(package_file.file_name().unwrap())
            .display()
    );
    println!(
        "portal_void_repository={}",
        options.output_directory.display()
    );
    println!(
        "portal_void_package_manifest={}",
        options
            .output_directory
            .join("package-manifest.txt")
            .display()
    );
    Ok(())
}

fn stage_package_files(
    options: &PackageAgentOptions,
    stage: &Path,
) -> Result<(), Box<dyn Error + Send + Sync>> {
    for directory in [
        "etc/portal/composition",
        "etc/sv/portal-agent",
        "etc/runit/runsvdir/default",
        "usr/libexec",
        "var/lib/portal",
    ] {
        fs::create_dir_all(stage.join(directory))?;
    }
    fs::copy(
        &options.endpoint_binary,
        stage.join("usr/libexec/portal-rescue-endpoint"),
    )?;
    fs::copy(
        &options.target_binary,
        stage.join("usr/libexec/portal-target"),
    )?;
    for name in ["composition.json", "composition.sha256"] {
        fs::copy(
            options.composition.join(name),
            stage.join("etc/portal/composition").join(name),
        )?;
    }
    if let Some(path) = &options.board_certificate {
        fs::copy(path, stage.join("etc/portal/board.der"))?;
    }
    if let Some(announce) = &options.agent_announce {
        fs::write(stage.join("etc/portal/announce"), format!("{announce}\n"))?;
    }
    #[cfg(unix)]
    std::os::unix::fs::symlink(
        "/etc/sv/portal-agent",
        stage.join("etc/runit/runsvdir/default/portal-agent"),
    )?;
    fs::write(stage.join("etc/sv/portal-agent/run"), service_script())?;
    make_executable(&stage.join("etc/sv/portal-agent/run"))?;
    make_executable(&stage.join("usr/libexec/portal-rescue-endpoint"))?;
    make_executable(&stage.join("usr/libexec/portal-target"))?;
    Ok(())
}

fn service_script() -> &'static [u8] {
    br##"#!/bin/sh
set -eu
exec >/dev/console 2>&1
echo "portal-agent: service starting"

recovery=/run/portal-recovery
mkdir -p "$recovery"
mount -L PORTALREC "$recovery" 2>/dev/null || true
journal="$recovery/handoff.journal"
if [ ! -f "$journal" ]; then
    echo "portal-agent: handoff journal missing: $journal"
    exit 1
fi
state=$(sed -n 's/^state=//p' "$journal")
if [ "$state" = "complete" ]; then
    rm -f /etc/runit/runsvdir/default/portal-agent
    exit 0
fi
if [ "$state" != "void-handoff-armed" ]; then
    echo "portal-agent: unexpected handoff state: $state"
    exit 1
fi
echo "portal-agent: handoff state accepted: $state"
sed "s/^state=.*/state=void-first-boot/" "$journal" > "$journal.tmp"
mv "$journal.tmp" "$journal"

announce=
if [ -f /etc/portal/announce ]; then
    announce=$(cat /etc/portal/announce)
else
    while :; do
        address=$(ip -4 -o addr show scope global | awk 'NR == 1 { sub(/\/.*/, "", $4); print $4 }')
        [ -n "$address" ] && break
        sleep 1
    done
    announce="$address:4545"
fi

set -- 0.0.0.0:4545 /var/lib/portal/rescue.der
if [ -f /etc/portal/board.der ]; then
    set -- "$@" --board-certificate /etc/portal/board.der
fi
set -- "$@" /etc/portal/composition --announce "$announce" \
    --completion-marker /run/portal-completion
echo "portal-agent: starting endpoint announce=$announce"
if ! /usr/libexec/portal-rescue-endpoint "$@"; then
    exit 1
fi
if [ ! -f /run/portal-completion ]; then
    echo "portal-agent: endpoint exited without completion"
    exit 1
fi
rm -f /run/portal-completion
exec /usr/libexec/portal-target complete --handoff-journal "$journal"
"##
}

fn run_chroot(root: &Path, script: String) -> Result<(), Box<dyn Error + Send + Sync>> {
    run_command(
        Command::new("chroot")
            .arg(root)
            .args(["/bin/sh", "-eu", "-c"])
            .arg(script),
    )
}

fn run_command(command: &mut Command) -> Result<(), Box<dyn Error + Send + Sync>> {
    let status = command.status()?;
    if !status.success() {
        return Err(format!("command failed with status: {status}: {command:?}").into());
    }
    Ok(())
}

fn require_file(path: &Path) -> Result<(), Box<dyn Error + Send + Sync>> {
    if path.is_file() {
        Ok(())
    } else {
        Err(format!("required file is missing: {}", path.display()).into())
    }
}

fn sha256_file(path: &Path) -> Result<String, Box<dyn Error + Send + Sync>> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buffer = [0u8; 1024 * 1024];
    loop {
        let bytes = file.read(&mut buffer)?;
        if bytes == 0 {
            break;
        }
        hasher.update(&buffer[..bytes]);
    }
    Ok(hasher
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect())
}

fn make_executable(path: &Path) -> Result<(), Box<dyn Error + Send + Sync>> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut permissions = fs::metadata(path)?.permissions();
        permissions.set_mode(0o755);
        fs::set_permissions(path, permissions)?;
    }
    Ok(())
}

struct MountGuard {
    path: PathBuf,
}

impl MountGuard {
    fn mount(
        program: &str,
        arguments: &[&str],
        source: &Path,
        target: &Path,
    ) -> Result<Self, Box<dyn Error + Send + Sync>> {
        run_command(
            Command::new(program)
                .args(arguments)
                .arg(source)
                .arg(target),
        )?;
        Ok(Self {
            path: target.to_owned(),
        })
    }

    fn bind(source: &Path, target: &Path) -> Result<Self, Box<dyn Error + Send + Sync>> {
        fs::create_dir_all(target)?;
        run_command(
            Command::new("mount")
                .args(["--bind"])
                .arg(source)
                .arg(target),
        )?;
        Ok(Self {
            path: target.to_owned(),
        })
    }
}

impl Drop for MountGuard {
    fn drop(&mut self) {
        let _ = Command::new("umount").arg(&self.path).status();
    }
}

#[cfg(test)]
mod tests {
    use super::service_script;

    #[test]
    fn service_script_uses_positional_composition_and_safe_optional_args() {
        let script = std::str::from_utf8(service_script()).expect("service script is UTF-8");

        assert!(script.contains("set -- \"$@\" --board-certificate /etc/portal/board.der"));
        assert!(script.contains("set -- \"$@\" /etc/portal/composition --announce"));
        assert!(script.contains("--completion-marker /run/portal-completion"));
        assert!(
            script.contains("/usr/libexec/portal-target complete --handoff-journal \"$journal\"")
        );
        assert!(script.contains("/usr/libexec/portal-rescue-endpoint \"$@\""));
        assert!(!script.contains("--composition /etc/portal/composition"));
    }
}
