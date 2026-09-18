# Portal board reference

`portal-board-reference` composes the transport-neutral `portal-board` storage
with the native HTTP/3 transport from `portal-board-server`.

Run it locally with a self-signed certificate:

```powershell
cargo run -p portal-board-reference -- 0.0.0.0:4646 .\target\portal-board\server.der
```