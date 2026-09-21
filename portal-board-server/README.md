# Portal board server transport

`portal-board-server` defines the native QUIC/HTTP/3 transport for the
standalone reference board process. It owns the QUIC listener, request
routing, and compact binary snapshot framing used by the Portal client. Its
public `run` entrypoint owns the reference board storage; board storage is not
injected by Portal callers.

The board offers its contract and nothing else: read all occupied slots of an
endpoint, or write one packet to a randomly chosen slot. It requests no client
certificate, credential, or authorization header; callers do not verify its
certificate; and it emits no logs or diagnostics. Portal callers encrypt and
authenticate packet bytes to their recipient before posting; the board passes
those bytes through opaquely and learns no identity, channel, or bootstrap
content. Network metadata is not hidden from the board. The native listener is
QUIC/HTTP/3 over UDP; a local reference server can be started with
`cargo run -p portal-board-reference -- 0.0.0.0:4646 --endpoint 0`.

The reference fleet exposes one assigned postbox per process. The standard
fleet has 16 processes and 16 postboxes:

```text
POST /board/v1/endpoint/{0..15}/post
POST /board/v1/endpoint/{0..15}/read
```

The reference composition is `portal-board-reference`, which supplies the
in-memory postbox and process entry point. The storage contract is listed in
the [Portal specification index](../spec/index.md).

The CI board-to-tunnel scenario hosts 16 independent native board servers, each
with its own UDP listener and in-memory storage. A companion fault-domain test
takes one server offline while the remaining board servers continue discovery.

The board-to-tunnel journey benchmark uses this transport with Portal sessions
and writes `target/portal-e2e-timing.json` and
`target/portal-e2e-swimlane.svg`:

```powershell
cargo bench -p portal-board-reference --bench journey -- board_to_tunnel_journey --output-format bencher
```
