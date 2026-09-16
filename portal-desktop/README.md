# Portal desktop proof

This package runs the first Portal-to-Portal service proof. One process hosts the board endpoint service, and two Portal processes publish/read a rendezvous announcement before establishing a QUIC connection, carrying an HTTP/3 request, and exchanging a unary gRPC-framed `Ping` message.

## Run it

Open three PowerShell terminals in the repository root.

In the first terminal:

```powershell
cargo run -p portal-desktop -- board
```

The board service listens on `127.0.0.1:4646`, owns 16 logical endpoint slots, and writes its development certificate to `target/portal-desktop/board.der`.

In the second terminal:

```powershell
cargo run -p portal-desktop -- endpoint
```

The endpoint listens on `127.0.0.1:4545` and writes its development certificate to `target/portal-desktop/server.der`.

In the third terminal:

```powershell
cargo run -p portal-desktop -- operator
```

The endpoint loads one frozen composition, publishes an independently authenticated full-payload replica at every board endpoint, and advances rounds after the configured replica quorum confirms. The operator loads the same composition, reads endpoints concurrently, accepts the configured replica quorum without waiting for the slowest endpoint, requires the configured continuous-round streak, reads the published tunnel certificate, connects to the endpoint, sends `hello from operator` to `/portal.v1.Portal/Ping`, and prints the endpoint response.

The same proof runs as an automated process test:

```powershell
cargo test -p portal-desktop --test two_process -- --nocapture
```

The endpoint prints the accepted peer and served path. A successful run ends with:

```text
operator received: endpoint received: hello from operator
```

The board-backed operator keeps attempting wake reconstruction indefinitely until it succeeds or you cancel it with `Ctrl-C`. There is no fixed discovery timeout.

Before that application exchange, the operator and endpoint prove possession of the minted channel over the fresh board rendezvous nonce. A valid board read alone cannot open the tunnel.

The first HTTP/3 exchange after that proof negotiates a four-timestamp wake-time basis. Each typed action, including Ping and `WriteBootImage`, carries its validity window and is accepted only when the full clock-uncertainty window fits inside it.

The command accepts a listener address and certificate for the endpoint. Both endpoint and operator accept an optional pinned board certificate and frozen composition path:

```text
portal-desktop endpoint [address] [certificate] [--board-certificate path] [--composition path]
portal-desktop operator [--board-certificate path] [--composition path]
portal-desktop board [address] [certificate]
portal-desktop probe <public-board-host>
portal-desktop probe-roundtrip <synthetic-board-host>
portal-desktop watch <public-board-host> [seconds] [--require-churn]
```

Collect a read-only evidence report from the rescue Portal through the authenticated session:

```powershell
cargo run -p portal-desktop -- operator `
	--board-certificate .\target\portal-desktop\board.der `
	--composition .\target\portal-composition `
	--evidence-output .\target\rescue-evidence.tsv
```

The report includes the rescue kernel and command line, mounts and memory, dmesg, block devices, network interfaces, PCI/USB bindings, DRM connector state, framebuffer, and `/dev/dri` visibility. The endpoint exposes fixed evidence collectors rather than arbitrary remote command execution.

## Historical raw-image experiment

The original admin proof can still send a typed raw boot-image instruction to a rescue fixture. This path is retained for compatibility and testing; it is not the production physical handoff. Fetch the pinned Void live image on demand; the 1 GB payload is not stored in this repository:

```powershell
.\portal-rescue\fetch-void-image.ps1 `
	-Flavor base `
	-OutputDirectory (Join-Path $env:TEMP 'portal-void')
$voidImage = Join-Path $env:TEMP 'portal-void\void-live-x86_64-20250202-base.iso'
```

After the rescue endpoint has booted and announced through the board, send the image to the target whole disk from the desktop Portal:

```powershell
cargo run -p portal-desktop -- operator `
	--board-certificate .\target\portal-desktop\board.der `
	--composition .\target\portal-composition `
	--boot-image $voidImage `
	--target-device /dev/nvme0n1
```

The target device is a path on the rescue box. The rescue side rejects partitions, removable disks, disks with mounted children or active holders, and targets smaller than the declared image. The endpoint hashes the received stream, flushes the device, and returns the completed byte count and digest. This raw-writes the Void live image for the historical fixture experiment; it does not create the production Portal-managed GPT layout.

The production physical workflow keeps the same verified composition and Portal session but uses `--partition-target /dev/nvme0n1`. The rescue revalidates the inventoried model, serial, capacity, mounts, and holders immediately before writing the Rust-owned GPT layout; Void content is provisioned into the resulting `VOID` partition afterward.

The board remains an anonymous opaque value service. The verified composition owns channel identity, authenticated encryption, confirmation streak, replica count, and read quorum. The runtime prints `PORTAL_BOARD_POLICY_SOURCE=verified-manifest`, `PORTAL_BOARD_REPLICATION=full-packet-replication-v1`, `quorum_confirmed=`, and `BOARD_READ_QUORUM=` as the positive architecture indicators to preserve.

`probe` performs read-only HTTP/3 availability checks against all 16 board endpoints and is safe to run against a live production board. Each line identifies the logical board node, configured address, observing environment, resolved address family, elapsed time, and restriction class. `probe-roundtrip` posts and reads an opaque payload at every endpoint; use it only with a separate synthetic board deployment so it cannot replace a live Portal rendezvous.

`watch` repeatedly reads the production board, hashes opaque values with SHA-256, reports which logical endpoints change between scans, and reports the public round header as `round:count` groups. It does not decrypt or write the board, so round movement and changing hashes indicate live board traffic without exposing payload contents.

With `--require-churn`, `watch` fulfills `BOARD_WATCH_CHURN=ok` only after all 16 logical endpoints have changed at least once. It fails with the number of endpoints that remained unchanged when the time budget expires. The Cloudflare desktop QEMU proof runs this invariant probe alongside the rescue publisher and operator.

Network restrictions are reported at the transport boundary: `dns-resolution`, `ipv6-unavailable`, `udp-timeout`, `quic-handshake`, `http3`, and `board-response`. A single node can show multiple address-level facts, such as an unusable IPv6 route plus a blocked IPv4 UDP/443 path.

The Cloudflare board service has an optional isolated synthetic deployment for the round-trip probe. Its host is supplied through `PORTAL_BOARD_SYNTHETIC_HOST`; the production host for the read-only probe is `PORTAL_BOARD_HOST`. The scheduled workflow keeps these paths separate.