use std::{
    fs,
    net::UdpSocket,
    process::{Command, Stdio},
    thread,
    time::Duration,
};

#[test]
fn endpoint_and_operator_complete_ping_over_loopback() {
    let socket = UdpSocket::bind("127.0.0.1:0").expect("reserve loopback port");
    let address = socket.local_addr().expect("read loopback port");
    drop(socket);

    let certificate_path = std::env::temp_dir().join(format!(
        "portal-desktop-test-{}-{}.der",
        std::process::id(),
        address.port()
    ));
    let _ = fs::remove_file(&certificate_path);
    let executable = env!("CARGO_BIN_EXE_portal-desktop");
    let address_text = address.to_string();
    let certificate_text = certificate_path.to_string_lossy().into_owned();

    let mut endpoint = Command::new(executable)
        .args(["endpoint", &address_text, &certificate_text])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn endpoint");

    let ready = (0..100).any(|_| {
        if certificate_path.is_file() {
            true
        } else {
            thread::sleep(Duration::from_millis(10));
            false
        }
    });
    assert!(ready, "endpoint did not publish its certificate");

    let operator = Command::new(executable)
        .args(["operator", &address_text, &certificate_text])
        .output()
        .expect("run operator");
    if !operator.status.success() {
        let _ = endpoint.kill();
        let _ = endpoint.wait();
        panic!(
            "operator failed: {}",
            String::from_utf8_lossy(&operator.stderr)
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

    let _ = fs::remove_file(certificate_path);
}
