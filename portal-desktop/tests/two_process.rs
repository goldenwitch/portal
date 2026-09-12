use std::{
    fs,
    net::UdpSocket,
    process::{Command, Stdio},
    thread,
    time::Duration,
};

#[test]
fn portal_instances_complete_ping_through_board() {
    let board_address = reserve_loopback_address();
    let tunnel_address = reserve_loopback_address();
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
    let _ = fs::remove_file(&board_certificate_path);
    let _ = fs::remove_file(&tunnel_certificate_path);
    let executable = env!("CARGO_BIN_EXE_portal-desktop");
    let board_address_text = board_address.to_string();
    let tunnel_address_text = tunnel_address.to_string();
    let board_certificate_text = board_certificate_path.to_string_lossy().into_owned();
    let tunnel_certificate_text = tunnel_certificate_path.to_string_lossy().into_owned();

    let mut board = Command::new(executable)
        .args(["board", &board_address_text, &board_certificate_text])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn board service");
    assert!(
        wait_for_file(&board_certificate_path),
        "board did not publish its certificate"
    );

    let mut endpoint = Command::new(executable)
        .args([
            "endpoint",
            &tunnel_address_text,
            &tunnel_certificate_text,
            &board_address_text,
            &board_certificate_text,
        ])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn endpoint");

    assert!(
        wait_for_file(&tunnel_certificate_path),
        "endpoint did not publish its certificate"
    );

    let operator = Command::new(executable)
        .args([
            "operator",
            &tunnel_address_text,
            &tunnel_certificate_text,
            &board_address_text,
            &board_certificate_text,
        ])
        .output()
        .expect("run operator");
    if !operator.status.success() {
        let _ = endpoint.kill();
        let endpoint_output = endpoint
            .wait_with_output()
            .expect("wait for endpoint after operator failure");
        let _ = board.kill();
        let board_output = board.wait_with_output().expect("wait for board service");
        panic!(
            "operator failed: {}; endpoint stdout: {}; endpoint stderr: {}; board stdout: {}; board stderr: {}",
            String::from_utf8_lossy(&operator.stderr),
            String::from_utf8_lossy(&endpoint_output.stdout),
            String::from_utf8_lossy(&endpoint_output.stderr),
            String::from_utf8_lossy(&board_output.stdout),
            String::from_utf8_lossy(&board_output.stderr),
        );
    }

    let endpoint_output = endpoint.wait_with_output().expect("wait for endpoint");
    assert!(
        endpoint_output.status.success(),
        "endpoint failed: {}",
        String::from_utf8_lossy(&endpoint_output.stderr)
    );
    assert!(String::from_utf8_lossy(&operator.stdout)
        .contains("operator received: endpoint received: hello from operator"));

    let _ = board.kill();
    let _ = board.wait();
    let _ = fs::remove_file(board_certificate_path);
    let _ = fs::remove_file(tunnel_certificate_path);
}

fn reserve_loopback_address() -> std::net::SocketAddr {
    let socket = UdpSocket::bind("127.0.0.1:0").expect("reserve loopback port");
    let address = socket.local_addr().expect("read loopback port");
    drop(socket);
    address
}

fn wait_for_file(path: &std::path::Path) -> bool {
    (0..200).any(|_| {
        if path.is_file() {
            true
        } else {
            thread::sleep(Duration::from_millis(10));
            false
        }
    })
}
