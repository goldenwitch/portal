# Choosing the stream limits

The `[session]` settings bound what one session's streams may hold
([step 12](../spec/steps/12-session.md#opening)). The
[manifest](../spec/manifest.md#constraints) checks only that they are in
order, so keeping them in proportion is the minter's part.

## `stream_limit` and `stream_total`

`stream_limit` is how many streams one side may hold open at once, and so how
many HTTP/3 requests a tunnel carries: the pitcher lets a catcher hold twice
`stream_limit`, and one more for the control request. `stream_total` is how
many one side opens over the session's life. Each stream a side has finished
leaves a few bytes behind, so that a late request for it can still be
answered, so `stream_total` also bounds that memory. A community whose
sessions open one stream per request should set it high. One whose sessions
open a fixed set of streams can set it equal to `stream_limit`, so no stream
is opened in place of one that closed.

## `stream_window_bytes` and `session_window_bytes`

A side keeps every byte it wrote until the peer acknowledges it, to send it
again on a new tunnel, and the peer acknowledges only what its application has
read. `stream_window_bytes` bounds this on one stream, and
`session_window_bytes` across them, so together they bound what one session
holds on each side. A stream's throughput is at most `stream_window_bytes` per
round trip, so the window should cover the bandwidth-delay product of the
slowest path the community expects. The reference values, 1 MiB per stream
and 16 MiB per session, carry about 80 Mbit/s per stream at 100 ms.
