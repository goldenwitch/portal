use std::{
    collections::{HashMap, HashSet},
    fs, io,
    net::SocketAddr,
    path::Path,
    time::Duration,
};

use tokio::{task::JoinHandle, time::sleep};

use super::{
    boot::{BootJournal, BootSupervisor},
    config::Config,
    process, stage,
};

const SOURCE_FILE: &str = "/tmp/portal-board-sources";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Lease {
    pub interface: String,
    pub address: String,
}

pub fn start() {
    std::mem::drop(tokio::spawn(interface_supervisor()));
    std::mem::drop(tokio::spawn(route_supervisor()));
}

pub async fn wait_for_network<J: BootJournal>(
    config: &Config,
    supervisor: &BootSupervisor<J>,
) -> Result<Vec<Lease>, super::boot::SupervisorError> {
    let mut attempt = 0_u64;
    loop {
        let leases = read_leases();
        stage::emit(format!("PORTAL_DHCP_SCAN={attempt}"));
        stage::emit(format!(
            "PORTAL_DHCP_LEASES={} announce_interface={}",
            leases.len(),
            leases
                .first()
                .map(|lease| lease.interface.as_str())
                .unwrap_or("none")
        ));
        update_sources(&leases);
        source_snapshot(&leases);
        supervisor.network_observation(attempt, leases.len())?;
        if !leases.is_empty() {
            stage::emit(format!(
                "PORTAL_NETWORK_ANNOUNCE_INTERFACE={}",
                leases[0].interface
            ));
            stage::emit(format!("PORTAL_NETWORK_LEASES={}", leases.len()));
            refresh_resolver();
            return Ok(leases);
        }
        if attempt >= config.network_wait_seconds {
            attempt = 0;
        } else {
            attempt = attempt.saturating_add(1);
        }
        sleep(Duration::from_secs(1)).await;
    }
}

pub fn announce_address(config: &Config, leases: &[Lease]) -> io::Result<String> {
    if let Some(announce) = &config.announce {
        return Ok(announce.clone());
    }
    let port = config
        .listen
        .parse::<SocketAddr>()
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?
        .port();
    let address = leases
        .first()
        .map(|lease| lease.address.as_str())
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "no DHCP address available"))?;
    Ok(format!("{address}:{port}"))
}

async fn interface_supervisor() {
    let mut dhcp_tasks = HashMap::<String, JoinHandle<()>>::new();
    let mut seen_virtual = HashSet::new();
    let mut snapshots = HashMap::<String, String>::new();
    loop {
        let entries = match fs::read_dir("/sys/class/net") {
            Ok(entries) => entries,
            Err(error) => {
                stage::emit(format!("PORTAL_INTERFACE_SCAN_FAILED error={error}"));
                sleep(Duration::from_secs(1)).await;
                continue;
            }
        };
        for entry in entries.flatten() {
            let interface = entry.file_name().to_string_lossy().into_owned();
            if interface == "lo" {
                continue;
            }
            if !entry.path().join("device").exists() {
                if seen_virtual.insert(interface.clone()) {
                    stage::emit(format!(
                        "PORTAL_INTERFACE_SKIP interface={interface} reason=virtual"
                    ));
                }
                continue;
            }
            if !dhcp_tasks.contains_key(&interface) {
                if let Err(error) = process::bring_interface_up(&interface).await {
                    stage::emit(format!(
                        "PORTAL_INTERFACE_UP_FAILED interface={interface} error={error}"
                    ));
                }
                let task_interface = interface.clone();
                dhcp_tasks.insert(
                    interface.clone(),
                    tokio::spawn(async move { dhcp_loop(task_interface).await }),
                );
                stage::emit(format!(
                    "PORTAL_DHCP_SUPERVISOR=running interface={interface}"
                ));
            }
            let snapshot = interface_snapshot(&interface);
            if snapshots.get(&interface) != Some(&snapshot) {
                snapshots.insert(interface.clone(), snapshot.clone());
                stage::emit(format!(
                    "PORTAL_INTERFACE interface={interface} kind=hardware state={snapshot}"
                ));
            }
        }
        update_sources(&read_leases());
        sleep(Duration::from_secs(1)).await;
    }
}

async fn dhcp_loop(interface: String) {
    loop {
        let log_path = format!("/tmp/portal-dhcp-{interface}.log");
        match process::run_dhcp(&interface, Path::new(&log_path)).await {
            Ok(status) => stage::emit(format!(
                "PORTAL_DHCP_PROCESS_EXIT interface={interface} status={}",
                status.code().unwrap_or(-1)
            )),
            Err(error) => stage::emit(format!(
                "PORTAL_DHCP_PROCESS_FAILED interface={interface} error={error}"
            )),
        }
        sleep(Duration::from_secs(1)).await;
    }
}

async fn route_supervisor() {
    loop {
        if let Ok(entries) = fs::read_dir("/tmp") {
            for entry in entries.flatten() {
                let name = entry.file_name().to_string_lossy().into_owned();
                let Some(interface) = name.strip_prefix("portal-router.") else {
                    continue;
                };
                let Ok(gateway) = fs::read_to_string(entry.path()) else {
                    continue;
                };
                let gateway = gateway.trim();
                if gateway.is_empty() {
                    continue;
                }
                let marker = format!("/tmp/portal-route-{interface}-{gateway}");
                if Path::new(&marker).exists() {
                    continue;
                }
                match process::add_default_route(interface, gateway).await {
                    Ok(()) => {
                        let _ = fs::write(&marker, b"1\n");
                        stage::emit(format!(
                            "PORTAL_NETWORK_ROUTE interface={interface} gateway={gateway}"
                        ));
                    }
                    Err(error) => stage::emit(format!(
                        "PORTAL_NETWORK_ROUTE_FAILED interface={interface} gateway={gateway} error={error}"
                    )),
                }
            }
        }
        sleep(Duration::from_secs(1)).await;
    }
}

fn interface_snapshot(interface: &str) -> String {
    let read = |name: &str| {
        fs::read_to_string(format!("/sys/class/net/{interface}/{name}"))
            .unwrap_or_else(|_| "unknown".to_owned())
            .trim()
            .to_owned()
    };
    format!(
        "{}/{}/{}",
        read("operstate"),
        read("carrier"),
        read("address")
    )
}

pub fn read_leases() -> Vec<Lease> {
    let mut leases = Vec::new();
    let Ok(entries) = fs::read_dir("/tmp") else {
        return leases;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let Some(interface) = name.strip_prefix("portal-ip.") else {
            continue;
        };
        let Ok(address) = fs::read_to_string(entry.path()) else {
            continue;
        };
        let address = address.trim();
        if !address.is_empty() {
            leases.push(Lease {
                interface: interface.to_owned(),
                address: address.to_owned(),
            });
        }
    }
    leases.sort_unstable_by(|left, right| left.interface.cmp(&right.interface));
    leases
}

fn update_sources(leases: &[Lease]) {
    let temporary = "/tmp/portal-board-sources.supervisor.tmp";
    let contents = leases
        .iter()
        .map(|lease| format!("{}\n", lease.address))
        .collect::<String>();
    if process::open_source_file(Path::new(temporary))
        .and_then(|mut file| std::io::Write::write_all(&mut file, contents.as_bytes()))
        .and_then(|_| process::rename_source_file(Path::new(temporary), Path::new(SOURCE_FILE)))
        .is_err()
    {
        stage::emit("PORTAL_BOARD_SOURCES_UPDATE_FAILED=1");
    }
}

fn source_snapshot(leases: &[Lease]) {
    if leases.is_empty() {
        stage::emit("PORTAL_BOARD_SOURCES=none reason=no-dhcp-lease");
    } else {
        let sources = leases
            .iter()
            .map(|lease| lease.address.as_str())
            .collect::<Vec<_>>()
            .join(",");
        stage::emit(format!("PORTAL_BOARD_SOURCES={sources}"));
    }
}

fn refresh_resolver() {
    let mut contents = String::new();
    let Ok(entries) = fs::read_dir("/tmp") else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if !name.starts_with("portal-dns.") {
            continue;
        }
        if let Ok(value) = fs::read_to_string(entry.path()) {
            contents.push_str(&value);
        }
    }
    let _ = fs::write("/etc/resolv.conf", contents);
}
