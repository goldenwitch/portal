# Proposal: many streams in one session

Status: **for discussion.** Nothing in `spec/` changes until a human approves
the Step 12 amendment below.

## Need

Application developers want to open several independent, lightweight streams
over one session: each one ordered and reliable, with its own flow control,
and none of them stalling the others. QUIC already provides this. Today Portal
gives one byte stream per session, so an application has to multiplex on top
of it and suffers head-of-line blocking.

## Why Step 12 has to change

Step 12 fixes the conversation at **one** HTTP/3 request, `POST /`, on each
tunnel. That request carries `Hello` and a single stream as `Data`, `Ack`, and
`End` at offsets that survive a move to the next tunnel. `pipe.rs` treats a
second request as `InvalidMessage`. Any route to real QUIC streams therefore
amends Step 12. The only route that leaves the spec alone is a mux layer over
the single stream (an extension layer, like yamux). That is not QUIC
multiplexing: one lost packet stalls every substream. It stays available as a
fallback.

## Design in one paragraph

Each application stream is one HTTP/3 request on each tunnel that carries the
session, so each one is a QUIC bidirectional stream: multiplexed, flow
controlled by QUIC, with no head-of-line blocking between streams. Today's
`POST /` stays exactly as it is and becomes **stream 0**, the control stream.
Stream `n` is `POST /n`. Each stream keeps Step 12's `Data` / `Ack` / `End`
machinery and its own offsets, so it survives a move between tunnels the same
way the single stream does now. HTTP/3 lets only the client open requests. So
a stream that the tunnel's pitcher-side portal opens is announced on stream 0,
and the catcher opens the request for it.

## Wire changes (Step 12 amendment)

### Stream ids

- Ids are per session, `U64`, and never reused. Id 0 is the control stream,
  which both sides hold from the start.
- Tunnel roles can swap between the tunnels of one session, because a portal
  that both pitches and catches can meet its peer either way. So ids are split
  by the session keys, which are fixed for the session: the side whose
  `session_public` is the lesser byte string opens even ids from 2, and the
  other side opens odd ids from 1. Each side opens its ids in increasing order.

### Requests

| Request | Body messages | Meaning |
| --- | --- | --- |
| `POST /` | `Hello`, `Data`, `Ack`, `End`, **`Open`** | Stream 0, unchanged, plus `Open` |
| `POST /n`, `n` ≥ 1 in canonical decimal | `Data`, `Ack`, `End` | Stream `n` |

New message on stream 0:

| Kind | Message | Payload |
| --- | --- | --- |
| 4 | `Open` | `U64(id)`: the sender opened stream `id` and asks the tunnel's catcher to open its request |

Rules:

- The catcher MUST NOT open a request for stream `n` ≥ 1 before its tunnel is
  carrying. The pitcher MUST fail a request for an id that is neither one the
  catcher's side opens nor one the pitcher has sent in an `Open`, with
  `InvalidMessage`.
- On each tunnel once it is carrying, the catcher opens a request for every
  stream that is still unfinished: those its own side opened, and those the
  peer has announced. The pitcher sends `Open` again on each new tunnel for
  every stream it opened that is still unfinished and has no request on that
  tunnel.
- The `Data` / `Ack` / `End` rules of Step 12 apply per stream, in the
  stream's own request body: per-stream offsets, resent from the
  acknowledged offset on a later tunnel, and kept until acknowledged.
  Acknowledgements travel on the stream they acknowledge, so a stalled stream
  never holds back another's acknowledgements.
- A request body ends once its stream has finished both ways (each side has
  acknowledged the other's `End`), which retires the QUIC stream.
- A side MUST NOT open a stream after it has sent stream 0's `End`. The
  session is over when every stream it holds, stream 0 included, has finished
  both ways. This generalizes today's "each side has acknowledged the other's
  `End`".

### Compatibility

A session that never opens a stream other than 0 is byte for byte today's
conversation. A peer built before the amendment closes a tunnel with
`InvalidMessage` the first time it sees `Open` or a second request. It fails
loudly and never corrupts data. The settings say no message carries a version
marker, and this proposal adds none. A community that needs a hard guarantee
should gate streams on a manifest setting (see open question 2).

## Rejected alternatives

- **Frame multiplexing inside the one request** (add a stream id to
  `Data`/`Ack`/`End`): a small spec change, but every stream shares one QUIC
  stream, so this gives head-of-line blocking and one shared flow-control
  window, which is what we are trying to avoid.
- **WebTransport over HTTP/3**: this would give server-initiated streams
  natively. But `h3`'s WebTransport support is experimental, it adds extended
  CONNECT and SETTINGS negotiation to a tunnel that Step 11 keeps minimal, and
  we would still need our own offsets to survive a move between tunnels. It
  adds weight without removing any of the design.
- **Raw QUIC streams beside HTTP/3**: this breaks the "Tunneling MUST be
  http/3 over QUIC" invariant, and HTTP/3 forbids unknown bidirectional
  streams anyway.
- **The catcher keeps idle requests open for the pitcher to claim**: this
  saves the one round trip that a pitcher-side open costs, but it adds a pool,
  credit accounting, and more states. It is a possible later optimization.

## Rust API sketch

```rust
let portal = Portal::open("portal.key", find)?;   // still AsyncRead + AsyncWrite: stream 0
let mut s = portal.open_stream()?;                // PortalStream: AsyncRead + AsyncWrite
s.write_all(b"hello").await?;                     // buffered until a tunnel carries it
let mut t = portal.accept_stream().await?;        // the next stream the peer opened
s.id();                                           // u64, as on the wire
s.close();                                        // as Portal::close, for this stream only
```

- Opening does not wait for the peer, the same as `Portal::open` and `write`
  today.
- `Portal::close` and `Portal::abort` cover every stream. `PortalState`'s
  `Progress` stays the sum over all streams, and a per-stream state is
  available from the stream.

## Implementation outline (`portal/src/pipe.rs`)

1. Pull the single-stream fields of `Pipe` (`outbound`, `written` / `acked` /
   `received`, `peer_end`, `acknowledged*`, `ack_due`, `eof`, `pending`) into
   a `Stream` struct held in `HashMap<u64, Stream>`. `pump` iterates over the
   streams.
2. `Link` holds one outgoing frame sender per stream request.
   `run_tunnel` spawns one request task per stream. On a caught tunnel it
   opens `POST /n`; on a pitched one it routes accepted requests by path. The
   current "second request is `Malformed`" check becomes "unknown id is
   `Malformed`".
3. Add `Frame::Open(u64)`, decoded only from stream 0.
4. Generalize `finished` and `End::Delivered` to "every stream finished both
   ways".
5. Tests: unit tests for id parity across swapped roles, for `Open` resent
   after a sever, and for one stream stalling without blocking another; plus
   an end-to-end test in `portal-cli/tests/rendezvous.rs` with several
   streams and `sever_tunnels` partway through.

## Open questions

1. **Reset.** Should a stream be abortable on its own (a `Reset(id)`, which
   maps to an HTTP/3 stream reset and drops its unacknowledged bytes), or is
   `End` plus `Portal::abort` enough for v1? Recommendation: add it. Without
   it, an application has no way to cancel one transfer.
2. **Stream limit.** Retained bytes are up to 1 MiB per stream, and that has
   to be bounded. Recommendation: a community setting `session_stream_limit`
   (the most unfinished streams a side may open) in the manifest's Lifecycle
   block. Both sides agree on it, and its presence also gates the feature per
   community. This touches `manifest.md` and the test vectors. The alternative
   is a fixed constant in the spec.
3. **Retention window.** Per stream (1 MiB each, today's value) or one
   session-wide budget shared fairly between streams? Recommendation: per
   stream, bounded by question 2.
4. **Stream 0 for applications.** Keep `Portal` itself as stream 0's
   reader and writer (no breaking change to the API), or make every
   application stream explicit and keep stream 0 for control only?
   Recommendation: keep it, so existing users see no change.
