# Portal board server transport

`portal-board-server` defines the native plain HTTP/1.1 transport for a board.
It owns TCP, request routing, and the compact binary snapshot framing used by
the current Portal client. It is generic over the
`portal::Board` implementation that it serves.

The endpoint is intentionally anonymous and unencrypted: it requests no
client certificate, credential, or authorization header, and it does not use
TLS. Portal callers encrypt and authenticate packet bytes before posting them;
the board passes those bytes through opaquely.

One process can expose the well-known set of 16 logical board endpoints:

```text
POST /board/v1/endpoint/{0..15}/post
POST /board/v1/endpoint/{0..15}/read
```

The reference composition is `portal-board-reference`, which supplies the
in-memory board and process entry point. The storage contract is listed in the
[Portal specification index](../spec/index.md).
