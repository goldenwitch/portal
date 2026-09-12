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

The endpoint publishes its tunnel rendezvous across the board slots. The operator reads the slots serially, reconstructs that rendezvous, reads the published tunnel certificate, connects to the endpoint, sends `hello from operator` to `/portal.v1.Portal/Ping`, and prints the endpoint response.

The same proof runs as an automated process test:

```powershell
cargo test -p portal-desktop --test two_process -- --nocapture
```

The endpoint prints the accepted peer and served path. A successful run ends with:

```text
operator received: endpoint received: hello from operator
```

The command accepts an optional address, certificate path, board address, and board certificate path:

```text
portal-desktop <endpoint|operator> [address] [certificate] [board-address] [board-certificate]
portal-desktop board [address] [certificate]
```

The board-backed proof uses a per-run development certificate and an opaque development packet codec. The service contract is the production-shaped boundary; encryption and richer reconstruction remain replaceable layers behind it.