# Step 12: Session

A session is one conversation between two portals that outlives the tunnels
that carry it. Each side holds a session key and an agreement key, and sends a
`Hello` on every tunnel: its two public keys, and its signature of the
tunnel's two pins. The one idea: a tunnel's pins belong to that tunnel alone,
and the two agreement keys give a key no one else holds, so only the two
portals that started a session can continue it or find it again.

## Session key and Hello

```math
\begin{aligned}
\mathtt{Hello} &= \mathtt{session\_public} \parallel
  \mathtt{agreement\_public} \parallel {} \\
  &\qquad \mathrm{Sign}(\mathtt{session\_private},
    \mathrm{Text}(\texttt{"portal.session"}) \parallel
    \mathtt{pin}_c \parallel \mathtt{pin}_p \parallel
    \mathtt{agreement\_public}) \\
\mathtt{rejoin\_key} &= \mathrm{MAC}(\mathtt{group\_key},
  \mathrm{Text}(\texttt{"portal.session.rejoin"}) \parallel {} \\
  &\qquad \mathrm{Agree}(\mathtt{agreement\_private},
    \mathtt{agreement\_public}') \parallel {} \\
  &\qquad \min(\mathtt{session\_public}, \mathtt{session\_public}') \parallel
  \max(\mathtt{session\_public}, \mathtt{session\_public}'))
\end{aligned}
```

- A session key is a fresh key pair of the `session` role's component, and an
  agreement key one of the `session_agreement` role's, both drawn from secure
  entropy. Their private keys MUST stay with the portal that drew them and
  MUST serve only that session.
- $\mathtt{pin}_c$ and $\mathtt{pin}_p$ are the tunnel's two pins, from
  Step 10.
- A primed name is the peer's. $\min$ and $\max$ are the lesser and the
  greater of the two keys as byte strings.

## Joining

```text
join(session, tunnel, hello) -> nothing
    hello is session_public ‖ agreement_public ‖ signature
    check session_public is not session's own
    check Verify(session_public,
            Text("portal.session") ‖ tunnel.pin_c ‖ tunnel.pin_p ‖ agreement_public,
            signature)
    check Agree with agreement_public does not fail
    if session has no peer:
        session.peer = the hello's two public keys
    if the hello's two public keys are session.peer:
        tunnel is joined
```

- Each side MUST send one `Hello` on every tunnel, before any other message.
- A failed `check` MUST fail with `PeerNotAuthorized`.

## Conversation

A session carries streams. Either side MAY open a stream, and each one is
ordered, reliable, and independent of the others. A stream is named by the
side that opened it and its number: each side numbers the streams it opens
from 1, in the order it opens them, and never reuses a number. On a tunnel, a
stream opened by the tunnel's catcher is `c/n`, and one opened by its pitcher
is `p/n`, where `n` is the stream's number in canonical decimal. A stream that
both sides hold can be `c/n` on one tunnel and `p/n` on another, since the two
sides can swap roles between tunnels.

On each tunnel the catcher sends one control request, `POST /`, and the
pitcher answers `200` at once. Once the tunnel is carrying, the catcher also
sends one stream request, `POST /c/n` or `POST /p/n`, for each stream it
carries there, and the pitcher answers each `200` at once. Each request's body
carries the catcher's messages and its response body carries the pitcher's,
each message $\mathrm{Prefixed}(\mathrm{U8}(\mathtt{kind}) \parallel
\mathtt{payload})$:

| Kind | Message | On | Payload |
| --- | --- | --- | --- |
| 0 | `Hello` | control | `Hello` |
| 1 | `Data` | stream | `U64(offset) ‖ bytes`, with 1 to `data_limit_bytes` bytes of `bytes` |
| 2 | `Ack` | stream | `U64(received) ‖ U8(ended)`, with `ended` 0 or 1 |
| 3 | `End` | stream | `U64(total)` |
| 4 | `Ready` | control | none |
| 5 | `Open` | control | `U8(by_catcher) ‖ U64(n)`, with `by_catcher` 0 or 1 |
| 6 | `Finish` | control | `U8(heard) ‖ U64(opened)`, with `heard` 0 or 1 |
| 7 | `Reset` | stream | `U64(code)` |

### Streams

Each side's half of a stream is a stream of bytes numbered from 0. `Data`
carries the sender's half from `offset`, and `End` gives its length. `Ack`
says the sender has taken its peer's half below `received`, and, with `ended`
1, all of it. A side MAY acknowledge less than it holds, and so bounds what
its peer sends next.

- A side MUST send an `Ack` first on each stream request, unless it sends a
  `Reset` there, and again on that request whenever what it says changes.
- A side MUST send its half of a stream on a request in order, from an offset
  its peer has acknowledged, and MUST NOT send a byte at or past the offset its
  peer has acknowledged plus `stream_window_bytes`.
- A side MUST NOT hold more than `session_window_bytes` of unacknowledged bytes
  across all its streams.
- A side MUST keep its half's bytes and its `End` until its peer acknowledges
  them, to send again on a later request.
- `Reset` ends a stream at once, in both directions, with a code its
  application chooses. A side that receives a `Reset` MUST answer it with
  one, unless it has sent one, and drops the stream's bytes. A side that has
  sent a `Reset` MUST send it again on each later request for that stream
  until it has received one.

A stream is **done** for a side once each side has acknowledged the other's
`End`, or once the side has both sent and received a `Reset` on it. A side
ends its body on a stream request once the stream is done for it. A request
for a stream that is already done for the side is answered with what ended
it: the `Ack` of the peer's whole half, or a `Reset`.

### Opening

- The catcher opens a stream's request, and the pitcher asks the catcher to
  open one by sending `Open` on the control request, naming the stream as the
  tunnel does: `by_catcher` 1 for `c/n` and 0 for `p/n`. A pitcher asks for
  a stream either side opened, since a stream can be done for the catcher and
  not yet for it.
- On each carrying tunnel, the catcher MUST open a request for each stream
  that is not done for it, unless it has already opened one there, and the
  pitcher MUST send `Open` once for each stream that is not done for it and
  has no request there. A catcher MUST open the request an `Open` asks for,
  unless it has already opened one there, even for a stream that is done for
  it, which it then answers.
- A catcher MUST NOT open a stream request on a tunnel that is not carrying.
  A pitcher MUST fail a second request for one stream on a tunnel, and a
  request for a `p/n` it has not opened, with `InvalidMessage`.
- A stream counts against its opener's `stream_limit` until it is done for
  the opener, so no more of a side's streams hold requests than its limit.
  The other side counts it until it has sent its `End` and its `Ack` of the
  opener's `End`, or until it has sent a `Reset`: each of those comes before
  the opener can be done, so the other side never counts more than the
  opener.
- A side MUST NOT open a stream while it counts `stream_limit` of its own,
  nor open more than `stream_total` over the session's life. A side MUST fail
  a stream whose number is past `stream_total`, or past the `opened` of the
  other side's `Finish`, or that would make the other side count more than
  `stream_limit`, with `InvalidMessage`, as it MUST an `Open` of a stream of
  its own that it never opened.

### Finishing

`Finish` says the sender opens no more streams, that it opened `opened` in
all, and, with `heard` 1, that it holds its peer's `Finish`. A side sends it
once its application closes the session, and again whenever what it says
changes. Once it has sent `Finish`, a side MUST NOT open a stream. A side has
**finished** its session once each side has heard the other's `Finish`, from
the side's own evidence, every stream the peer's `Finish` counts has reached
it, and every stream is done for it.

- A side MUST send `Finish` again on each new carrying tunnel once it has sent
  one.
- A `Finish` whose `opened` differs from an earlier one, or is less than the
  number of a stream of the sender's that has arrived, MUST fail with
  `InvalidMessage`, as one with `heard` 1 MUST before the side has sent
  `Finish`.
- A message outside this schema, or on a request that does not take it, MUST
  fail with `InvalidMessage` and close its tunnel, and one that breaks these
  rules SHOULD.

## States

Each side holds a state for every tunnel and one for its session. They change
as these two tables say, and the side does what its row says.

### A tunnel

A tunnel is ready when Step 11 produces it, joined when `join` has joined it,
and carrying when it carries the session.

| From | When | To | The side |
| --- | --- | --- | --- |
| ready | `join` joins it | joined | MUST send `Ready`, if it is the tunnel's catcher |
| ready | `join` does not join it | closed | MUST close it |
| joined | a `Ready` arrives | carrying | MUST send `Ready` before any other message, if it is the tunnel's pitcher |
| ready, joined | `handshake_budget_seconds` have passed since its handshake | closed | MUST close it |
| carrying | the side has finished its session | closed | ends its bodies |
| any | the far side closes it, or its connection ends (Step 11) | closed | |

- A side MUST NOT send `Open` or `Finish`, or open or answer a stream request,
  on a tunnel that is not carrying.
- The catcher sends `Ready` first, so on each tunnel the pitcher's session
  starts first.

### A session

A session has started once it has been linked.

| From | When | To | The side |
| --- | --- | --- | --- |
| seeking | a tunnel is joined | paired | has the peer `join` took |
| paired | its last joined tunnel closes | seeking | MAY make this change, and so take another peer |
| paired | a tunnel is carrying | linked | MUST NOT change its peer from now |
| linked | its last carrying tunnel closes | rejoining | |
| rejoining | a tunnel is carrying | linked | |
| rejoining | `rejoin_budget_seconds` have passed since it was last linked | over | MUST end the session |
| linked | the side has finished its session | over | |

How a side finds its peer follows from its session's state:

| State | The side |
| --- | --- |
| seeking, paired, rejoining | MUST keep a publication active (Step 4), poll (Step 7), or both |
| linked | MAY retire its publication and MAY stop polling |

- Two sides meet when one pitches and the other catches.
- Once its session has started, a side MUST seal and open pitches under
  `rejoin_key` in place of `group_key` (Steps 5 and 8).
- Before that, a side SHOULD also open pitches under the `rejoin_key` of each
  peer it has sent a `Ready`, until `rejoin_budget_seconds` after their last
  joined tunnel closed: that peer's session may have started.

## Consumes

- Each ready tunnel and its two pins, from Step 11.
- `group_key`, from Step 3.
- A publication, a poll, or both, from Steps 4 and 7.
- `stream_limit`, `stream_total`, `stream_window_bytes`, and
  `session_window_bytes`, from the manifest's `[session]` table.
- Secure entropy and a monotonic clock, from the portal's platform.

## Produces

- For each side, the tunnels that carry its session, and the streams its
  session carries.
