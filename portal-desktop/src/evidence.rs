use super::*;

#[cfg(target_os = "linux")]
use std::process::Command as ProcessCommand;

const MAX_EVIDENCE_VALUE_BYTES: usize = 64 * 1024;

pub(super) fn collect_evidence() -> EvidenceResponse {
    #[cfg(target_os = "linux")]
    {
        collect_linux_evidence()
    }
    #[cfg(not(target_os = "linux"))]
    {
        let mut response = EvidenceResponse::new(std::env::consts::OS);
        add_evidence(
            &mut response,
            "platform",
            std::env::consts::OS,
            "unsupported-runtime",
        );
        response
    }
}

pub(super) async fn capture_frame() -> FrameResponse {
    #[cfg(target_os = "linux")]
    {
        match capture_linux_frame().await {
            Ok(frame) => frame,
            Err(error) => FrameResponse::unavailable(error.to_string()),
        }
    }
    #[cfg(not(target_os = "linux"))]
    {
        FrameResponse::unavailable("frame capture is only supported on Linux rescue runtimes")
    }
}

#[cfg(target_os = "linux")]
async fn capture_linux_frame() -> Result<FrameResponse, Box<dyn Error + Send + Sync>> {
    const MAX_FRAMEBUFFER_BYTES: usize = 64 * 1024 * 1024;

    let dimensions = tokio_fs::read_to_string("/sys/class/graphics/fb0/virtual_size").await?;
    let (width, height) = dimensions
        .trim()
        .split_once(',')
        .ok_or("framebuffer virtual_size is invalid")?;
    let width: usize = width.parse()?;
    let height: usize = height.parse()?;
    if width == 0 || height == 0 {
        return Err("framebuffer dimensions are empty".into());
    }
    let bits_per_pixel: usize = tokio_fs::read_to_string("/sys/class/graphics/fb0/bits_per_pixel")
        .await?
        .trim()
        .parse()?;
    let bytes_per_pixel = bits_per_pixel.div_ceil(8);
    if !matches!(bits_per_pixel, 8 | 16 | 24 | 32) {
        return Err(format!("unsupported framebuffer depth: {bits_per_pixel}").into());
    }
    let stride = match tokio_fs::read_to_string("/sys/class/graphics/fb0/stride").await {
        Ok(value) => value.trim().parse()?,
        Err(_) => width
            .checked_mul(bytes_per_pixel)
            .ok_or("framebuffer stride overflowed")?,
    };
    let source_bytes = stride
        .checked_mul(height)
        .ok_or("framebuffer size overflowed")?;
    let image_bytes = width
        .checked_mul(height)
        .and_then(|pixels| pixels.checked_mul(3))
        .ok_or("screenshot size overflowed")?;
    if source_bytes > MAX_FRAMEBUFFER_BYTES || image_bytes > MAX_FRAMEBUFFER_BYTES {
        return Err("framebuffer is larger than the capture limit".into());
    }
    if stride < width.saturating_mul(bytes_per_pixel) {
        return Err("framebuffer stride is smaller than one visible row".into());
    }

    let framebuffer = tokio_fs::File::open("/dev/fb0").await?;
    let mut source = Vec::with_capacity(source_bytes);
    framebuffer
        .take((source_bytes as u64).saturating_add(1))
        .read_to_end(&mut source)
        .await?;
    if source.len() < source_bytes {
        return Err(format!(
            "framebuffer ended at {} bytes; expected {source_bytes}",
            source.len()
        )
        .into());
    }

    let header = format!("P6\n{width} {height}\n255\n");
    let mut ppm = Vec::with_capacity(header.len() + image_bytes);
    ppm.extend_from_slice(header.as_bytes());
    for row in 0..height {
        let row_start = row * stride;
        for column in 0..width {
            let pixel_start = row_start + column * bytes_per_pixel;
            let (red, green, blue) = match bits_per_pixel {
                32 => (
                    source[pixel_start + 2],
                    source[pixel_start + 1],
                    source[pixel_start],
                ),
                24 => (
                    source[pixel_start + 2],
                    source[pixel_start + 1],
                    source[pixel_start],
                ),
                16 => {
                    let value = u16::from_le_bytes([source[pixel_start], source[pixel_start + 1]]);
                    (
                        ((value >> 11) as u32 * 255 / 31) as u8,
                        (((value >> 5) & 0x3f) as u32 * 255 / 63) as u8,
                        ((value & 0x1f) as u32 * 255 / 31) as u8,
                    )
                }
                8 => {
                    let value = source[pixel_start];
                    (value, value, value)
                }
                _ => unreachable!(),
            };
            ppm.extend_from_slice(&[red, green, blue]);
        }
    }
    Ok(FrameResponse::ok(width as u32, height as u32, ppm))
}

fn add_evidence(
    response: &mut EvidenceResponse,
    key: &str,
    value: impl Into<String>,
    status: &str,
) {
    let mut value = value.into();
    if value.len() > MAX_EVIDENCE_VALUE_BYTES {
        value.truncate(MAX_EVIDENCE_VALUE_BYTES);
        value.push_str("\n[truncated]");
    }
    response.add(EvidenceEntry::new(key, value, status));
}

#[cfg(target_os = "linux")]
fn collect_linux_evidence() -> EvidenceResponse {
    let mut response = EvidenceResponse::new("linux-rescue");
    collect_file_evidence(
        &mut response,
        "kernel.release",
        "/proc/sys/kernel/osrelease",
    );
    collect_file_evidence(&mut response, "kernel.cmdline", "/proc/cmdline");
    collect_file_evidence(&mut response, "system.mounts", "/proc/mounts");
    collect_file_evidence(&mut response, "system.uptime", "/proc/uptime");
    collect_file_evidence(&mut response, "system.memory", "/proc/meminfo");
    collect_command_evidence(&mut response, "kernel.dmesg", "/bin/dmesg");
    collect_block_evidence(&mut response);
    collect_network_evidence(&mut response);
    collect_bus_evidence(&mut response, "pci", "/sys/bus/pci/devices");
    collect_bus_evidence(&mut response, "usb", "/sys/bus/usb/devices");
    collect_graphics_evidence(&mut response);
    collect_directory_evidence(&mut response, "devices.dri", "/dev/dri");
    add_evidence(
        &mut response,
        "devices.fb0",
        if Path::new("/dev/fb0").exists() {
            "present"
        } else {
            "absent"
        },
        "ok",
    );
    response
}

#[cfg(target_os = "linux")]
fn collect_file_evidence(response: &mut EvidenceResponse, key: &str, path: &str) {
    match fs::read_to_string(path) {
        Ok(value) => add_evidence(response, key, value, "ok"),
        Err(error) => add_evidence(response, key, error.to_string(), "unavailable"),
    }
}

#[cfg(target_os = "linux")]
fn collect_command_evidence(response: &mut EvidenceResponse, key: &str, command: &str) {
    match ProcessCommand::new(command).output() {
        Ok(output) => {
            let mut value = String::from_utf8_lossy(&output.stdout).into_owned();
            if !output.stderr.is_empty() {
                value.push_str("\n[stderr]\n");
                value.push_str(&String::from_utf8_lossy(&output.stderr));
            }
            add_evidence(
                response,
                key,
                value,
                if output.status.success() {
                    "ok"
                } else {
                    "command-failed"
                },
            );
        }
        Err(error) => add_evidence(response, key, error.to_string(), "unavailable"),
    }
}

#[cfg(target_os = "linux")]
fn collect_directory_evidence(response: &mut EvidenceResponse, key: &str, path: &str) {
    let mut names = Vec::new();
    match fs::read_dir(path) {
        Ok(entries) => {
            for entry in entries.flatten() {
                if let Some(name) = entry.file_name().to_str() {
                    names.push(name.to_owned());
                }
            }
            names.sort_unstable();
            add_evidence(response, key, names.join("\n"), "ok");
        }
        Err(error) => add_evidence(response, key, error.to_string(), "unavailable"),
    }
}

#[cfg(target_os = "linux")]
fn sysfs_value(path: &Path) -> Option<String> {
    fs::read_to_string(path)
        .ok()
        .map(|value| value.trim().to_owned())
}

#[cfg(target_os = "linux")]
fn sysfs_link(path: &Path) -> Option<String> {
    fs::read_link(path).ok().and_then(|value| {
        value
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
    })
}

#[cfg(target_os = "linux")]
fn collect_block_evidence(response: &mut EvidenceResponse) {
    let Ok(entries) = fs::read_dir("/sys/class/block") else {
        add_evidence(
            response,
            "storage.block-devices",
            "cannot read /sys/class/block",
            "unavailable",
        );
        return;
    };
    let mut names = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        names.push(name.clone());
        let path = entry.path();
        let details = [
            format!(
                "size={}",
                sysfs_value(&path.join("size")).unwrap_or_default()
            ),
            format!(
                "removable={}",
                sysfs_value(&path.join("removable")).unwrap_or_default()
            ),
            format!("ro={}", sysfs_value(&path.join("ro")).unwrap_or_default()),
            format!("partition={}", path.join("partition").exists()),
            format!(
                "driver={}",
                sysfs_link(&path.join("device/driver")).unwrap_or_else(|| "unbound".to_owned())
            ),
        ];
        add_evidence(
            response,
            &format!("storage.block.{name}"),
            details.join(" "),
            "ok",
        );
    }
    names.sort_unstable();
    add_evidence(response, "storage.block-devices", names.join("\n"), "ok");
}

#[cfg(target_os = "linux")]
fn collect_network_evidence(response: &mut EvidenceResponse) {
    let Ok(entries) = fs::read_dir("/sys/class/net") else {
        add_evidence(
            response,
            "network.interfaces",
            "cannot read /sys/class/net",
            "unavailable",
        );
        return;
    };
    let mut names = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        names.push(name.clone());
        let path = entry.path();
        let details = [
            format!(
                "operstate={}",
                sysfs_value(&path.join("operstate")).unwrap_or_default()
            ),
            format!(
                "carrier={}",
                sysfs_value(&path.join("carrier")).unwrap_or_default()
            ),
            format!(
                "address={}",
                sysfs_value(&path.join("address")).unwrap_or_default()
            ),
            format!(
                "driver={}",
                sysfs_link(&path.join("device/driver")).unwrap_or_else(|| "unbound".to_owned())
            ),
        ];
        add_evidence(
            response,
            &format!("network.interface.{name}"),
            details.join(" "),
            "ok",
        );
    }
    names.sort_unstable();
    add_evidence(response, "network.interfaces", names.join("\n"), "ok");
}

#[cfg(target_os = "linux")]
fn collect_bus_evidence(response: &mut EvidenceResponse, bus: &str, path: &str) {
    let Ok(entries) = fs::read_dir(path) else {
        add_evidence(
            response,
            &format!("{bus}.devices"),
            format!("cannot read {path}"),
            "unavailable",
        );
        return;
    };
    let mut names = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        names.push(name.clone());
        let device_path = entry.path();
        let driver = sysfs_link(&device_path.join("driver"));
        let details = [
            format!(
                "vendor={}",
                sysfs_value(&device_path.join("vendor")).unwrap_or_default()
            ),
            format!(
                "device={}",
                sysfs_value(&device_path.join("device")).unwrap_or_default()
            ),
            format!(
                "class={}",
                sysfs_value(&device_path.join("class")).unwrap_or_default()
            ),
            format!(
                "modalias={}",
                sysfs_value(&device_path.join("modalias")).unwrap_or_default()
            ),
            format!(
                "driver={}",
                driver.clone().unwrap_or_else(|| "unbound".to_owned())
            ),
        ];
        add_evidence(
            response,
            &format!("{bus}.device.{name}"),
            details.join(" "),
            if driver.is_some() { "ok" } else { "unbound" },
        );
    }
    names.sort_unstable();
    add_evidence(response, &format!("{bus}.devices"), names.join("\n"), "ok");
}

#[cfg(target_os = "linux")]
fn collect_graphics_evidence(response: &mut EvidenceResponse) {
    let Ok(entries) = fs::read_dir("/sys/class/drm") else {
        add_evidence(
            response,
            "graphics.drm",
            "cannot read /sys/class/drm",
            "unavailable",
        );
        return;
    };
    let mut names = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let path = entry.path();
        let status = sysfs_value(&path.join("status"));
        let modes = sysfs_value(&path.join("modes"));
        if status.is_some() || modes.is_some() {
            names.push(name.clone());
            add_evidence(
                response,
                &format!("graphics.drm.{name}"),
                format!(
                    "status={} modes={}",
                    status.unwrap_or_else(|| "unknown".to_owned()),
                    modes.unwrap_or_else(|| "none".to_owned())
                ),
                "ok",
            );
        }
    }
    names.sort_unstable();
    add_evidence(response, "graphics.drm", names.join("\n"), "ok");
}
