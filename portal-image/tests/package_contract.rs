#![cfg(target_os = "linux")]

use std::{
    error::Error,
    ffi::OsStr,
    fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::{Command, Output},
    time::{SystemTime, UNIX_EPOCH},
};

use portal_image::{CANONICAL_IMAGE_PATH, IMAGE_FILE_NAME};

const IMAGE_BYTES: u64 = 256 * 1024 * 1024;
const ESP_OFFSET: u64 = 2048 * 512;

#[test]
fn canonical_image_contains_the_rescue_package_contract() -> Result<(), Box<dyn Error>> {
    let repository = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .ok_or("portal-image has no repository parent")?
        .to_path_buf();
    let work_directory = temporary_directory()?;
    let result = build_and_check_image(&repository, &work_directory);
    if result.is_ok() {
        fs::remove_dir_all(&work_directory)?;
    } else {
        eprintln!(
            "packaging-contract artifacts retained at {}",
            work_directory.display()
        );
    }
    result
}

fn build_and_check_image(repository: &Path, work_directory: &Path) -> Result<(), Box<dyn Error>> {
    let input_directory = work_directory.join("inputs");
    let composition_directory = input_directory.join("composition");
    let output_directory = work_directory.join("output");
    let extracted_directory = work_directory.join("extracted-initramfs");
    let extracted_image_directory = work_directory.join("extracted-image");
    fs::create_dir_all(&composition_directory)?;
    fs::create_dir_all(&extracted_directory)?;
    fs::create_dir_all(&extracted_image_directory)?;

    let endpoint = configured_input(
        "PORTAL_IMAGE_ENDPOINT",
        repository.join("target/x86_64-unknown-linux-musl/release/portal-rescue-endpoint"),
    )?;
    let supervisor = configured_input(
        "PORTAL_IMAGE_SUPERVISOR",
        repository.join("target/x86_64-unknown-linux-musl/release/portal-rescue-supervisor"),
    )?;
    let kernel = input_directory.join("vmlinuz");
    let firmware_directory = input_directory.join("firmware");
    fs::create_dir_all(&firmware_directory)?;
    write_fixture(&kernel, b"portal rescue kernel fixture\n")?;
    write_fixture(
        &composition_directory.join("composition.json"),
        br#"{"composition":"package-contract"}
"#,
    )?;
    write_fixture(
        &composition_directory.join("composition.sha256"),
        b"0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef\n",
    )?;

    let busybox = configured_or_path("PORTAL_BUSYBOX", "busybox")?;
    let builder = repository.join("portal-image/build.sh");
    let mut build_command = Command::new("sh");
    build_command
        .arg(&builder)
        .arg(&output_directory)
        .current_dir(repository)
        .env("PORTAL_BINARY", &endpoint)
        .env("PORTAL_SUPERVISOR_BINARY", &supervisor)
        .env("PORTAL_KERNEL", &kernel)
        .env("PORTAL_COMPOSITION", &composition_directory)
        .env("PORTAL_BUSYBOX", &busybox)
        .env("PORTAL_FIRMWARE_ROOT", &firmware_directory)
        .env("PORTAL_REQUIRE_FIRMWARE", "0");
    run_successfully(&mut build_command, "portal-image builder")?;

    let canonical_image_name = Path::new(CANONICAL_IMAGE_PATH)
        .file_name()
        .ok_or("canonical image path has no file name")?;
    if canonical_image_name != OsStr::new(IMAGE_FILE_NAME) {
        return Err("canonical image path does not end in portal.img".into());
    }
    let image = output_directory.join(canonical_image_name);
    assert_file_size(&image, IMAGE_BYTES)?;
    assert_file_contents(&output_directory.join("portal/portal-rescue"), &endpoint)?;
    assert_file_contents(&output_directory.join("boot/vmlinuz"), &kernel)?;
    assert_file_contents(
        &output_directory.join("boot/grub/grub.cfg"),
        &repository.join("portal-image/boot/grub.cfg"),
    )?;
    run_checksum_check(&output_directory)?;

    let initramfs = output_directory.join("boot/initramfs");
    extract_initramfs(&initramfs, &extracted_directory)?;
    assert_extracted_rescue_package(
        &extracted_directory,
        &endpoint,
        &supervisor,
        &composition_directory,
    )?;

    extract_image_files(&image, &extracted_image_directory)?;
    assert_file_contents(&extracted_image_directory.join("portal-rescue"), &endpoint)?;
    assert_file_contents(
        &extracted_image_directory.join("vmlinuz"),
        &output_directory.join("boot/vmlinuz"),
    )?;
    assert_file_contents(
        &extracted_image_directory.join("initramfs"),
        &output_directory.join("boot/initramfs"),
    )?;
    assert_file_contents(
        &extracted_image_directory.join("grub.cfg"),
        &repository.join("portal-image/boot/grub.cfg"),
    )?;
    assert_file_contents(
        &extracted_image_directory.join("BOOTX64.EFI"),
        &output_directory.join("EFI/BOOT/BOOTX64.EFI"),
    )?;
    Ok(())
}

fn temporary_directory() -> Result<PathBuf, Box<dyn Error>> {
    let timestamp = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
    let path = std::env::temp_dir().join(format!(
        "portal-image-contract-{}-{timestamp}",
        std::process::id()
    ));
    fs::create_dir_all(&path)?;
    Ok(path)
}

fn configured_or_path(variable: &str, command_name: &str) -> Result<PathBuf, Box<dyn Error>> {
    if let Some(path) = std::env::var_os(variable) {
        return Ok(path.into());
    }
    let mut command = Command::new("sh");
    command.args(["-c", "command -v \"$1\"", "find-command", command_name]);
    let output = command.output()?;
    if !output.status.success() {
        return Err(format!("required command is missing: {command_name}").into());
    }
    let path = String::from_utf8(output.stdout)?.trim().to_owned();
    if path.is_empty() {
        return Err(format!("required command is missing: {command_name}").into());
    }
    Ok(path.into())
}

fn write_fixture(path: &Path, contents: &[u8]) -> Result<(), Box<dyn Error>> {
    fs::write(path, contents)?;
    Ok(())
}

fn configured_input(variable: &str, default: PathBuf) -> Result<PathBuf, Box<dyn Error>> {
    let path = std::env::var_os(variable)
        .map(PathBuf::from)
        .unwrap_or(default);
    if !path.is_file() {
        return Err(format!(
            "required rescue binary is missing: {} (set {variable} to override)",
            path.display()
        )
        .into());
    }
    Ok(path)
}

fn run_successfully(command: &mut Command, description: &str) -> Result<Output, Box<dyn Error>> {
    let output = command.output()?;
    if !output.status.success() {
        return Err(format!(
            "{description} failed: status={} stdout={} stderr={}",
            output.status,
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        )
        .into());
    }
    Ok(output)
}

fn assert_file_size(path: &Path, expected: u64) -> Result<(), Box<dyn Error>> {
    let actual = fs::metadata(path)?.len();
    if actual != expected {
        return Err(format!("{} has {actual} bytes; expected {expected}", path.display()).into());
    }
    Ok(())
}

fn assert_file_contents(actual: &Path, expected: &Path) -> Result<(), Box<dyn Error>> {
    let actual_contents = fs::read(actual)?;
    let expected_contents = fs::read(expected)?;
    if actual_contents != expected_contents {
        return Err(format!("{} does not match {}", actual.display(), expected.display()).into());
    }
    Ok(())
}

fn run_checksum_check(output_directory: &Path) -> Result<(), Box<dyn Error>> {
    let mut command = Command::new("sha256sum");
    command
        .args(["--check", "SHA256SUMS"])
        .current_dir(output_directory);
    run_successfully(&mut command, "portal image checksums")?;
    Ok(())
}

fn extract_initramfs(initramfs: &Path, destination: &Path) -> Result<(), Box<dyn Error>> {
    let mut command = Command::new("sh");
    command
        .args([
            "-c",
            "gzip -dc \"$1\" | cpio -id --quiet",
            "extract-initramfs",
        ])
        .arg(initramfs)
        .current_dir(destination);
    run_successfully(&mut command, "initramfs extraction")?;
    Ok(())
}

fn assert_extracted_rescue_package(
    extracted_directory: &Path,
    endpoint: &Path,
    supervisor: &Path,
    composition_directory: &Path,
) -> Result<(), Box<dyn Error>> {
    let init = extracted_directory.join("init");
    let init_contents = fs::read_to_string(&init)?;
    if !init_contents.contains("exec /portal/portal-rescue-supervisor") {
        return Err("initramfs /init does not execute the Rust supervisor".into());
    }
    assert_file_contents(&extracted_directory.join("portal/portal-rescue"), endpoint)?;
    assert_file_contents(
        &extracted_directory.join("portal/portal-rescue-supervisor"),
        supervisor,
    )?;
    assert_executable(&extracted_directory.join("init"), "initramfs /init")?;
    assert_executable(
        &extracted_directory.join("portal/portal-rescue"),
        "initramfs endpoint",
    )?;
    assert_executable(
        &extracted_directory.join("portal/portal-rescue-supervisor"),
        "initramfs supervisor",
    )?;
    assert_file_contents(
        &extracted_directory.join("portal/composition/composition.json"),
        &composition_directory.join("composition.json"),
    )?;
    assert_file_contents(
        &extracted_directory.join("portal/composition/composition.sha256"),
        &composition_directory.join("composition.sha256"),
    )?;
    Ok(())
}

fn extract_image_files(image: &Path, destination: &Path) -> Result<(), Box<dyn Error>> {
    let image_spec = format!("{}@@{ESP_OFFSET}", image.display());
    for (source, name) in [
        ("::/portal/portal-rescue", "portal-rescue"),
        ("::/boot/vmlinuz", "vmlinuz"),
        ("::/boot/initramfs", "initramfs"),
        ("::/boot/grub/grub.cfg", "grub.cfg"),
        ("::/EFI/BOOT/BOOTX64.EFI", "BOOTX64.EFI"),
    ] {
        let target = destination.join(name);
        let mut command = Command::new("mcopy");
        command.env("MTOOLS_SKIP_CHECK", "1").args([
            "-i",
            &image_spec,
            source,
            target.to_str().ok_or("invalid target path")?,
        ]);
        run_successfully(&mut command, "image file extraction")?;
    }
    Ok(())
}

fn assert_executable(path: &Path, description: &str) -> Result<(), Box<dyn Error>> {
    if fs::metadata(path)?.permissions().mode() & 0o111 == 0 {
        return Err(format!("{description} is not executable").into());
    }
    Ok(())
}
