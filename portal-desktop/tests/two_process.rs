use std::{
    fs,
    io::{BufRead, BufReader, Read},
    net::UdpSocket,
    process::{Child, Command, Stdio},
    sync::{
        mpsc::{self, Receiver, RecvTimeoutError, Sender},
        Mutex, OnceLock,
    },
    thread,
    time::{Duration, Instant},
};

use portal_compose::{
    mint, BoardManifest, BoardPolicyManifest, BoardServerManifest, ContractManifest,
    ExecutionEntryPoint, MintOptions, ProtocolManifest,
};

enum WorkerEvent {
    Stdout(String),
    Stderr(String),
}

struct WorkerPromise {
    child: Child,
    events: Receiver<WorkerEvent>,
    history: Vec<String>,
}

impl WorkerPromise {
    fn wait_for(&mut self, needle: &str) -> String {
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                panic!(
                    "timed out waiting for {needle}; worker history:\n{}",
                    self.history.join("\n")
                );
            }
            match self.events.recv_timeout(remaining) {
                Ok(event) => {
                    let line = match event {
                        WorkerEvent::Stdout(line) => format!("stdout: {line}"),
                        WorkerEvent::Stderr(line) => format!("stderr: {line}"),
                    };
                    let found = line.contains(needle);
                    self.history.push(line.clone());
                    if found {
                        return line;
                    }
                }
                Err(RecvTimeoutError::Timeout) => {
                    panic!(
                        "timed out waiting for {needle}; worker history:\n{}",
                        self.history.join("\n")
                    );
                }
                Err(RecvTimeoutError::Disconnected) => {
                    panic!(
                        "worker exited before {needle}; history:\n{}",
                        self.history.join("\n")
                    );
                }
            }
        }
    }

    fn diagnostics(&self) -> String {
        self.history.join("\n")
    }

    fn wait(&mut self) -> std::process::ExitStatus {
        self.child.wait().expect("wait for worker")
    }
}

impl Drop for WorkerPromise {
    fn drop(&mut self) {
        if self
            .child
            .try_wait()
            .expect("check worker status")
            .is_none()
        {
            let _ = self.child.kill();
        }
    }
}

fn spawn_worker(executable: &str, arguments: &[String]) -> WorkerPromise {
    let mut child = Command::new(executable)
        .args(arguments)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn Portal worker");
    let stdout = child.stdout.take().expect("capture worker stdout");
    let stderr = child.stderr.take().expect("capture worker stderr");
    let (sender, receiver) = mpsc::channel();
    spawn_line_forwarder(stdout, sender.clone(), false);
    spawn_line_forwarder(stderr, sender, true);
    WorkerPromise {
        child,
        events: receiver,
        history: Vec::new(),
    }
}

fn spawn_line_forwarder<R: Read + Send + 'static>(
    reader: R,
    sender: Sender<WorkerEvent>,
    stderr: bool,
) {
    thread::spawn(move || {
        for line in BufReader::new(reader).lines().map_while(Result::ok) {
            let event = if stderr {
                WorkerEvent::Stderr(line)
            } else {
                WorkerEvent::Stdout(line)
            };
            if sender.send(event).is_err() {
                break;
            }
        }
    });
}

#[test]
fn portal_instances_complete_ping_through_loopback_board() {
    run_portal_instances(false);
}

#[test]
fn portal_instances_complete_ping_through_non_loopback_board() {
    run_portal_instances(true);
}

fn run_portal_instances(non_loopback: bool) {
    static PROCESS_TEST_LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    let _process_test_guard = PROCESS_TEST_LOCK
        .get_or_init(|| Mutex::new(()))
        .lock()
        .expect("lock Portal process proof");
    let board_family =
        std::env::var("PORTAL_TEST_BOARD_FAMILY").unwrap_or_else(|_| "ipv4".to_owned());
    let board_address = if non_loopback {
        reserve_non_loopback_address()
    } else {
        reserve_loopback_address(&board_family)
    };
    let tunnel_address = if non_loopback {
        reserve_non_loopback_address()
    } else {
        reserve_loopback_address("ipv4")
    };
    let board_certificate_path = std::env::temp_dir().join(format!(
        "portal-desktop-board-test-{}-{}.der",
        std::process::id(),
        board_address.port()
    ));
    let tunnel_certificate_path = std::env::temp_dir().join(format!(
        "portal-desktop-tunnel-test-{}-{}.der",
        std::process::id(),
        tunnel_address.port()
    ));
    let composition_path = std::env::temp_dir().join(format!(
        "portal-desktop-composition-test-{}-{}",
        std::process::id(),
        board_address.port()
    ));
    let _ = fs::remove_file(&board_certificate_path);
    let _ = fs::remove_file(&tunnel_certificate_path);
    let _ = fs::remove_dir_all(&composition_path);
    let board_address_text = board_address.to_string();

    mint(&MintOptions {
        output_directory: composition_path.clone(),
        composition_id: Some("desktop-board-proof".to_owned()),
        portal_entropy_hex: None,
        contract: ContractManifest::remote_shell(),
        protocol: ProtocolManifest::default(),
        board: Some(BoardManifest {
            profile: "standard-v1".to_owned(),
            servers: (0..16)
                .map(|index| BoardServerManifest {
                    id: format!("board-{index:02}"),
                    address: board_address_text.clone(),
                    server_name: "localhost".to_owned(),
                })
                .collect(),
            policy: BoardPolicyManifest::default(),
        }),
        policy: None,
        channel: None,
        entrypoints: vec![
            ExecutionEntryPoint {
                name: "desktop".to_owned(),
                kind: "desktop".to_owned(),
                target: "x86_64-pc-windows-msvc".to_owned(),
            },
            ExecutionEntryPoint {
                name: "rescue".to_owned(),
                kind: "uefi-initramfs".to_owned(),
                target: "x86_64-unknown-linux-musl".to_owned(),
            },
        ],
    })
    .expect("mint test composition");

    let executable = env!("CARGO_BIN_EXE_portal-desktop");
    let tunnel_address_text = tunnel_address.to_string();
    let board_certificate_text = board_certificate_path.to_string_lossy().into_owned();
    let tunnel_certificate_text = tunnel_certificate_path.to_string_lossy().into_owned();
    let composition_text = composition_path.to_string_lossy().into_owned();

    let mut board = spawn_worker(
        executable,
        &[
            "board".to_owned(),
            board_address_text.clone(),
            board_certificate_text.clone(),
        ],
    );
    board.wait_for("board service listening");

    let mut endpoint = spawn_worker(
        executable,
        &[
            "endpoint".to_owned(),
            tunnel_address_text.clone(),
            tunnel_certificate_text.clone(),
            "--board-certificate".to_owned(),
            board_certificate_text.clone(),
            "--composition".to_owned(),
            composition_text.clone(),
        ],
    );
    endpoint.wait_for("endpoint listening on");
    endpoint.wait_for("endpoint board round 0 dispatched");
    endpoint.wait_for("quorum_confirmed=3");

    let mut operator = spawn_worker(
        executable,
        &[
            "operator".to_owned(),
            "--board-certificate".to_owned(),
            board_certificate_text,
            "--composition".to_owned(),
            composition_text,
        ],
    );
    if let Err(error) = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        operator.wait_for("BOARD_READ_QUORUM");
        operator.wait_for("operator received: endpoint received: hello from operator");
    })) {
        panic!(
            "operator promise failed: {error:?}\noperator:\n{}\nendpoint:\n{}\nboard:\n{}",
            operator.diagnostics(),
            endpoint.diagnostics(),
            board.diagnostics()
        );
    }

    assert!(operator.wait().success(), "operator failed");
    endpoint.wait_for("endpoint served");
    assert!(endpoint.wait().success(), "endpoint failed");

    let _ = board.child.kill();
    let _ = board.wait();
    let _ = fs::remove_file(board_certificate_path);
    let _ = fs::remove_file(tunnel_certificate_path);
    let _ = fs::remove_dir_all(composition_path);
}

fn reserve_loopback_address(family: &str) -> std::net::SocketAddr {
    let bind_address = match family {
        "ipv4" => "127.0.0.1:0",
        "ipv6" => "[::1]:0",
        other => panic!("unsupported test board family: {other}"),
    };
    let socket = UdpSocket::bind(bind_address).expect("reserve loopback port");
    let address = socket.local_addr().expect("read loopback port");
    drop(socket);
    address
}

fn reserve_non_loopback_address() -> std::net::SocketAddr {
    let socket = UdpSocket::bind("0.0.0.0:0").expect("bind non-loopback route probe");
    socket
        .connect("192.0.2.1:9")
        .expect("select non-loopback IPv4 route");
    let local_ip = socket
        .local_addr()
        .expect("read non-loopback route address")
        .ip();
    assert!(
        !local_ip.is_loopback(),
        "route probe selected loopback address"
    );
    drop(socket);

    let socket =
        UdpSocket::bind(std::net::SocketAddr::new(local_ip, 0)).expect("reserve non-loopback port");
    let address = socket.local_addr().expect("read non-loopback port");
    drop(socket);
    address
}
