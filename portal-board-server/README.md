# Portal board server transport

`portal-board-server` defines the native HTTP/3 transport for a board. It owns
QUIC, TLS, HTTP/3, request routing, and the protobuf snapshot representation
used by the current Portal client. It is generic over the `portal_board::Board`
implementation that it serves.

The reference composition is `portal-board-reference`, which supplies the
in-memory board and process entry point. The storage contract is documented in
[`portal-board/README.md`](../portal-board/README.md); the free Cloudflare
Durable Objects composition is documented in
[`portal-board/cloudflare/README.md`](../portal-board/cloudflare/README.md).
