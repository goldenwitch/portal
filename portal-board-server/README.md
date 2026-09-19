# Portal board server transport

`portal-board-server` defines the native QUIC/HTTP/3 transport for a board. It
owns the QUIC listener, request routing, and the compact binary snapshot
framing used by the Portal client. It is generic over the `portal::Board`
implementation that it serves.

The board offers its contract and nothing else: read all occupied slots of an
endpoint, or write one packet to a randomly chosen slot. It requests no client
certificate, credential, or authorization header; callers do not verify its
certificate; and it emits no logs or diagnostics. Portal callers encrypt and
authenticate packet bytes to their recipient before posting; the board passes
those bytes through opaquely and learns no identity, channel, or bootstrap
content. Network metadata is not hidden from the board. The native listener is
QUIC/HTTP/3 over UDP; a local reference server can be started with
`cargo run -p portal-board-reference -- 0.0.0.0:4646`.

One process can expose the well-known set of 16 logical board endpoints:

```text
POST /board/v1/endpoint/{0..15}/post
POST /board/v1/endpoint/{0..15}/read
```

The reference composition is `portal-board-reference`, which supplies the
in-memory board and process entry point. The storage contract is listed in the
[Portal specification index](../spec/index.md).
