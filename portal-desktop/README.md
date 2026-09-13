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

The endpoint loads one frozen composition, publishes an authenticated chunk at every board endpoint, and continues publishing channel rounds. The operator loads the same composition, attempts decryption at every endpoint, reconstructs the complete chunk set, requires the configured continuous-round streak, reads the published tunnel certificate, connects to the endpoint, sends `hello from operator` to `/portal.v1.Portal/Ping`, and prints the endpoint response.

The same proof runs as an automated process test:

```powershell
cargo test -p portal-desktop --test two_process -- --nocapture
```

The endpoint prints the accepted peer and served path. A successful run ends with:

```text
operator received: endpoint received: hello from operator
```

Before that application exchange, the operator and endpoint prove possession of the minted channel over the fresh board rendezvous nonce. A valid board read alone cannot open the tunnel.

The first HTTP/3 exchange after that proof negotiates a four-timestamp wake-time basis. The Ping action carries its validity window and is accepted only when the full clock-uncertainty window fits inside it.

The command accepts an optional address, certificate path, board address, board certificate path, and frozen composition path:

```text
portal-desktop <endpoint|operator> [address] [certificate] [board-address] [board-certificate] [--composition path]
portal-desktop board [address] [certificate]
```

The board remains an anonymous opaque value service. Channel identity, authenticated encryption, chunk reconstruction, and continuous decryption are consumer-owned and frozen by the verified composition.