# Portal board server

`portal-board-server` is the native HTTP/3 adapter for the transport-neutral
`portal-board` storage crate. It owns QUIC, TLS, HTTP/3, request routing, and
the protobuf snapshot representation used by the current Portal client.

Run it locally with a self-signed certificate:

```powershell
cargo run -p portal-board-server -- 0.0.0.0:4646 .\target\portal-board\server.der
```

The storage contract is documented in [`portal-board/README.md`](../portal-board/README.md).
The free Cloudflare Durable Objects adapter is documented in
[`portal-board/cloudflare/README.md`](../portal-board/cloudflare/README.md).
