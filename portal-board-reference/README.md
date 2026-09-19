# Portal board reference

`portal-board-reference` composes `portal::InMemoryBoard` with the plain
QUIC/HTTP/3 transport from `portal-board-server`. One process owns the
well-known set of 16 logical board endpoints. The listener uses UDP.

Run it locally on a non-privileged port:

```powershell
cargo run -p portal-board-reference -- 0.0.0.0:4646
```