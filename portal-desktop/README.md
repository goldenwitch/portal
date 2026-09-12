# Portal desktop proof

This package runs the first two-process portal service proof. One process acts as the rescue endpoint and one acts as the operator. They establish a loopback QUIC connection, carry an HTTP/3 request, and exchange a unary gRPC-framed `Ping` message.

## Run it

Open two PowerShell terminals in the repository root.

In the first terminal:

```powershell
cargo run -p portal-desktop -- endpoint
```

The endpoint listens on `127.0.0.1:4545` and writes its development certificate to `target/portal-desktop/server.der`.

In the second terminal:

```powershell
cargo run -p portal-desktop -- operator
```

The operator reads the published certificate, connects to the endpoint, sends `hello from operator` to `/portal.v1.Portal/Ping`, and prints the endpoint response.

The same proof runs as an automated process test:

```powershell
cargo test -p portal-desktop --test two_process -- --nocapture
```

The endpoint prints the accepted peer and served path. A successful run ends with:

```text
operator received: endpoint received: hello from operator
```

The command accepts an optional address and certificate path:

```text
portal-desktop <endpoint|operator> [address] [certificate]
```

This proof uses an explicit loopback rendezvous and a per-run development certificate. The next transport iteration can feed the same protocol conversation from the moving board rendezvous.