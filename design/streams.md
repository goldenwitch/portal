# Proposal: many streams in one session

Status: **implemented.** Step 12, the manifest's `[session]` table, and
`guidance/streams.md` are now authoritative. This note keeps the reasoning.
Where the result differs from what follows:

- The API is `Portal::open_stream` and `Portal::accept_stream`, since
  `Portal::open` already opens the portal.
- A stream's ending is `PortalStream::done()`, a future, with `ending()` to
  look without waiting and `close()` to let the stream go and wait in one call.
  It is `Finished`, `Reset { code, by_peer }`, or `Unfinished(End)` when the
  session ended first, in place of a per-stream `state()`.
- `Finish` carries `heard`, so each side knows the other holds its `Finish`,
  as `Ack`'s `ended` does for a stream's end.
- A side acknowledges what its application has read, not what has arrived, so
  a stream that is not read holds back only itself.
- Each side counts a stream against `stream_limit` by its own evidence, and
  the rules make the receiving side never count more than the opener, so an
  opener that obeys the limit is never refused for a close still in flight.
  A `Reset` is answered with one, for the same reason. Nothing in `spec/` changes until a
human approves the Step 12 and manifest amendments below.

## Need

A session is the durable relationship between two portals. It outlives the
tunnels that carry it. Today a session exposes exactly one byte stream, and
`Portal` *is* that stream. Applications instead want to open and accept many
streams over one session, asynchronously. Each stream should be ordered and
reliable, have its own flow control, and never stall the others.

Streams are virtual objects at the application level. Portal maps them onto
whatever tunnels carry the session at the moment. When a tunnel breaks or the
peer is rejoined, the stream is unaffected: it only pauses.

## Decisions taken (from review)

1. A stream is an application-level object. A session gains the ability to
   open and accept many of them, asynchronously.
2. Every limit lives in the manifest: how many streams, whether streams can be
   opened once a session is under way, and the buffer limits.
3. `Portal` is no longer a stream. It becomes the session handle, and all
   application bytes travel on explicit streams.
4. The mapping onto QUIC is free, raw QUIC streams included. See
   [Transport mapping](#transport-mapping). The recommendation there keeps
   HTTP/3 because it costs nothing we need.
5. `stream_total` stands as the lifetime cap.
6. Portal keeps the abstraction simple: either side may open, and streams
   share the session window round-robin. Policy beyond the manifest's limits,
   such as who may open or priorities, belongs to extension layers such as
   portal-contracts. See
   [What extension layers build on](#what-extension-layers-build-on).

## Model

```text
Session (Portal)  ─ one per connect; outlives tunnels; holds the limits
 ├─ Stream a      ─ opened by either side; ordered, reliable, own flow control
 ├─ Stream b
 └─ …
Tunnel (QUIC connection) ─ zero or more at a time; each carries every open stream
```

- Either side may open a stream at any time the manifest allows, including
  before the session has found its peer. A stream's bytes are buffered until a
  tunnel carries the session, just as `write` does today.
- A stream has two halves, and each half ends on its own (`End`). A stream is
  **finished** once each side has acknowledged the other's `End`.
- A stream can be **reset**: either side drops it at once, along with its
  unacknowledged bytes. The application gets an error and not an end of file.

## Manifest: a new `[session]` table

A required table after `[lifecycle]`, so the community hash covers it:

```abnf
session-table = LF %s"[session]" LF
                %s"stream_limit = " uint LF
                %s"stream_total = " uint LF
                %s"stream_window_bytes = " uint LF
                %s"session_window_bytes = " uint LF
```

| Setting | Meaning | Reference value |
| --- | --- | --- |
| `stream_limit` | The most streams one side may hold open (not yet finished or reset) at once | 64 |
| `stream_total` | The most streams one side may open over the session's life. Setting it equal to `stream_limit` means no stream is opened once one has closed | 2^63 - 1 |
| `stream_window_bytes` | The most bytes a side holds unacknowledged on one stream. Past it, that stream's writes wait | 1048576 |
| `session_window_bytes` | The most bytes a side holds unacknowledged across all its streams. Past it, every stream's writes wait | 16777216 |

Constraints:

- Each value is positive.
- `stream_limit` ≤ `stream_total`.
- `stream_window_bytes` ≤ `session_window_bytes`.
- `stream_window_bytes` ≥ `data_limit_bytes`.

A peer that opens past `stream_limit` or `stream_total` breaks the session's
rules, and its tunnel fails with `InvalidMessage`. The application's `open`
waits while its own side is at `stream_limit`, and fails once its side has
reached `stream_total`.

`data_limit_bytes` stays in the Protocol block, since it is a schema bound and
not a policy choice.

This changes the grammar, so every existing community is re-minted. That
covers the `communities/` reference files, the test vectors in `manifest.md`
and `extensions.md`, and the step tests. Communities minted under the old
grammar no longer parse. No message carries a version marker, so this is the
honest break.

## Wire: Step 12 amendment

### Stream names

Each side numbers the streams it opens from 1, in order: its first stream is
1, its second is 2, and so on, never reused. A stream is named by who opened it
and its number. On the wire, "who" is relative to the tunnel. A stream opened
by this tunnel's catcher-side portal is `c/n`, and one opened by its
pitcher-side portal is `p/n`. Tunnel roles can swap between the tunnels of one
session, so the same stream can be `c/3` on one tunnel and `p/3` on the next.
Each portal knows its own role on every tunnel, so a name never needs either
peer's keys. That means a stream can be named the moment it is opened, before
any peer is known.

### Requests on each tunnel

| Request | Body messages | Purpose |
| --- | --- | --- |
| `POST /` | `Hello`, `Ready`, `Open`, `Finish` | Control: join the tunnel and announce streams. It carries no application bytes. |
| `POST /c/n` or `POST /p/n`, `n` in canonical decimal | `Data`, `Ack`, `End`, `Reset` | One stream |

Messages are `Prefixed(U8(kind) ‖ payload)`, as now.

| Kind | Message | Where | Payload |
| --- | --- | --- | --- |
| 0 | `Hello` | control | unchanged |
| 1 | `Data` | stream | `U64(offset) ‖ bytes`, 1 to `data_limit_bytes` bytes |
| 2 | `Ack` | stream | `U64(received) ‖ U8(ended)` |
| 3 | `End` | stream | `U64(total)` |
| 4 | `Ready` | control | none. It replaces today's first `Ack` as the message that moves a tunnel from joined to carrying: the catcher sends it once `join` joins, and the pitcher sends it once the catcher's arrives. |
| 5 | `Open` | control | `U64(n)`: the pitcher-side portal opened stream `n` and asks the catcher to open `POST /p/n` |
| 6 | `Finish` | control | none: the sender opens no more streams |
| 7 | `Reset` | stream | `U64(code)`: the sender drops the stream |

### Rules

- **Joining is unchanged.** `Hello` comes first on the control request. The
  tunnel state table keeps ready, joined, carrying, and closed, with `Ready`
  standing where the first `Ack` stood. The session state table is unchanged.
- **Opening.** On each carrying tunnel, the catcher opens one request for each
  stream that is neither finished nor reset. That includes the streams its
  own side opened and those the peer announced with `Open`. The pitcher
  sends `Open` on each carrying tunnel for each of its streams that has no
  request there yet. A catcher MUST NOT open a stream request before its
  tunnel is carrying. A pitcher MUST fail a request for a `p/n` it has not
  announced, and a `c/n` past the limits, with `InvalidMessage`.
- **Bytes.** Step 12's `Data` / `Ack` / `End` rules apply to each stream on
  that stream's own request. Each stream has its own offsets, is kept until
  acknowledged, and is resent from the acknowledged offset on a later tunnel.
  Acknowledgements travel on the stream they acknowledge.
- **Reset.** `Reset` is final. The receiver drops the stream and acknowledges
  nothing more on it, and the stream no longer counts against
  `stream_limit`. A reset that arrives on any tunnel resets the stream
  everywhere. The sender keeps the `Reset` and resends it on later tunnels
  until a request for that stream on a carrying tunnel has carried it.
- **Retiring.** A stream request's bodies end once the stream is finished or
  reset. That retires its QUIC stream, so a short-lived stream costs one QUIC
  stream on one tunnel.
- **Ending.** A side sends `Finish` once its application has closed the
  session handle and none of its streams remains open. Once a side has sent
  `Finish`, it MUST NOT open another stream. The session is over when each
  side has sent `Finish` and every stream is finished or reset. This replaces
  "each side has acknowledged the other's `End`".

## Transport mapping

You have allowed raw QUIC streams. I recommend we **keep one HTTP/3 request
per stream**:

- Each request already is one QUIC bidirectional stream. Multiplexing, the
  per-stream flow control, and the absence of head-of-line blocking all come
  from QUIC, whatever framing sits on top.
- AGENTS.md's hard invariant reads "Tunneling MUST be http/3 over QUIC".
  Sending raw QUIC streams beside HTTP/3 breaks HTTP/3 itself, because
  RFC 9114 makes an unknown bidirectional stream a connection error. So it
  would also mean amending that invariant and Step 11's ALPN `h3`.
- The only cost is that a stream opened by the tunnel's pitcher-side portal
  waits one round trip (`Open`, then the catcher's request) before its first
  byte. With raw streams, the pitcher could open the stream itself.

If that round trip matters, the cheaper fix inside HTTP/3 is for the catcher
to keep a few idle `POST /p/next` requests open, which the pitcher claims.
That adds no new transport. I suggest we measure before we build either.

## Rust API sketch

```rust
let portal = Portal::open("portal.key", find)?;    // the session; no longer AsyncRead/AsyncWrite
let mut s: PortalStream = portal.open().await?;    // waits only while at stream_limit
s.write_all(b"hello").await?;                      // buffered until a tunnel carries it
let mut t = portal.accept().await?;                // the next stream the peer opened
tokio::spawn(async move { /* streams are Send + 'static and outlive the call that made them */ });
s.shutdown().await?;                               // End: this half is done
t.reset(code);                                     // Reset
portal.close();                                    // Finish once open streams finish; existing streams run on
portal.abort();                                    // every tunnel and stream closes now
```

- `Portal` is cheap to share: `open` and `accept` take `&self`, so one task
  can accept while others open.
- `PortalStream` implements `AsyncRead` and `AsyncWrite` and has a
  `state()` with its own progress. `PortalState` keeps the session's status,
  plus totals over all streams and the counts of open and opened streams.
- `Delivered`, `Abandoned`, and `Broken` describe a session as today. A
  stream also has its own ending: delivered, reset by this side, reset by the
  peer, or broken with the session.
- The `open` example becomes one stream each way. Existing callers move from
  `portal.write_all(..)` to `portal.open().await?.write_all(..)`.

## Implementation outline

- `portal-core`: parse, render, and constrain `[session]`, re-mint the
  reference communities, and update the vectors.
- `portal/src/pipe.rs`:
  1. Move the single-stream state (`outbound`, offsets, `peer_end`,
     acknowledgements, `pending`) into `Stream`, held in a map keyed by
     `(opener, n)`. Add the session-wide window and the counters for open and
     opened streams.
  2. Each `Link` holds a control sender and one sender per stream request.
     `run_tunnel` runs the control request and spawns one task per stream
     request. Caught tunnels open requests, and pitched tunnels route the
     requests they accept by path.
  3. Add the `Ready`, `Open`, `Finish`, and `Reset` frames, and the per-request
     schema checks.
  4. Generalize finishing and ending to all streams plus `Finish`.
- Tests: unit tests for naming across swapped roles, for limits (`open` waits,
  a peer past the limit fails), for a stalled stream not blocking another, and
  for `Open` and `Reset` resent after a sever. End to end, in
  `portal-cli/tests/rendezvous.rs`: many concurrent streams both ways with
  `sever_tunnels` partway through, and a session whose sides swap tunnel roles.

## What extension layers build on

`spec/extensions.md` says an extension layer needs nothing beyond what a
`PortalKey` and a session expose. So the session API exposes enough for a
layer to impose its own policy, without adding any hook:

- `PortalStream::opener()`, either `Local` or `Peer`, and `number()`. A layer
  that allows only one side to open resets the streams it does not accept.
- `PortalStream::reset(code)`, with the code delivered to the peer. A layer can
  define its own codes.
- Each stream's `AsyncWrite`. A layer that wants priorities schedules its own
  writes across its streams. Portal adds no priority to the wire.

## Scheduling

When `session_window_bytes` binds, streams with bytes waiting take turns
round-robin, one `Data` each. That is a local choice and not a wire rule, and
the spec says only that a side MUST NOT exceed either window.
