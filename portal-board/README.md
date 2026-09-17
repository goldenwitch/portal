# Portal board

`portal-board` defines the public opaque board surface and provides the Rust
reference server. The board owns one current byte value per endpoint; Portal
rendezvous, cryptography, quorum, and contract meaning live above this surface.

## Surface

```text
POST /board/v1/endpoint/{0..15}/post  -> 204
POST /board/v1/endpoint/{0..15}/read  -> 200 bytes or 204 empty
```

A post replaces the current value for one endpoint. Reads return a snapshot.
Packets are opaque to the board and are limited to 256 KiB.

## Reference server

Run the HTTP/3 reference server with a self-signed certificate:

```powershell
cargo run -p portal-board -- 0.0.0.0:4646 .\target\portal-board\server.der
```

The Rust reference is the executable surface contract. Hosted deployments can
adapt the same operations to their storage and edge runtime.