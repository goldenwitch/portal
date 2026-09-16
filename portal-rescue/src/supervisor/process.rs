use std::{
    fs::{self, File, OpenOptions},
    io,
    path::Path,
    process::{ExitStatus, Stdio},
};

use tokio::process::{Child, Command};

const IFCONFIG: &str = "/bin/ifconfig";
const ROUTE: &str = "/bin/route";
const UDHCPC: &str = "/bin/udhcpc";
const DHCP_SCRIPT: &str = "/etc/udhcpc/default.script";
const ENDPOINT: &str = "/portal/portal-rescue";

pub fn spawn_endpoint(arguments: &[String], reboot_proof_only: bool) -> io::Result<Child> {
    Command::new(ENDPOINT)
        .args(arguments)
        .env("PORTAL_BOARD_SOURCE_FILE", "/tmp/portal-board-sources")
        .env(
            "PORTAL_REBOOT_PROOF_ONLY",
            if reboot_proof_only { "1" } else { "0" },
        )
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
}

pub async fn bring_interface_up(interface: &str) -> io::Result<()> {
    let status = Command::new(IFCONFIG)
        .args([interface, "up"])
        .status()
        .await?;
    success_or_error(status, IFCONFIG)
}

pub async fn run_dhcp(interface: &str, log_path: &Path) -> io::Result<ExitStatus> {
    let stdout = OpenOptions::new()
        .create(true)
        .append(true)
        .open(log_path)?;
    let stderr = stdout.try_clone()?;
    Command::new(UDHCPC)
        .args([
            "-f",
            "-i",
            interface,
            "-t",
            "5",
            "-T",
            "1",
            "-s",
            DHCP_SCRIPT,
        ])
        .stdout(Stdio::from(stdout))
        .stderr(Stdio::from(stderr))
        .status()
        .await
}

pub async fn add_default_route(interface: &str, gateway: &str) -> io::Result<()> {
    let status = Command::new(ROUTE)
        .args([
            "add", "default", "gw", gateway, "metric", "100", "dev", interface,
        ])
        .status()
        .await?;
    success_or_error(status, ROUTE)
}

pub async fn poweroff() {
    let _ = Command::new("/bin/poweroff").arg("-f").status().await;
}

fn success_or_error(status: ExitStatus, program: &str) -> io::Result<()> {
    if status.success() {
        Ok(())
    } else {
        Err(io::Error::other(format!(
            "{program} exited with {}",
            status.code().unwrap_or(-1)
        )))
    }
}

pub fn open_source_file(path: &Path) -> io::Result<File> {
    OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(true)
        .open(path)
}

pub fn rename_source_file(source: &Path, destination: &Path) -> io::Result<()> {
    fs::rename(source, destination)
}
