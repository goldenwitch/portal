# What a pass visits

A portal runs its session in one task, the *pipe* ([`pipe.rs`](../portal/src/pipe.rs)). Each time something happens,
the pipe makes a *pass*, which sends whatever is owed on the tunnels. A pass visits the streams that changed since the
last one, so its cost follows from what happened and not from how many streams are open. An application can then try
many things at once, each on a stream of its own, and pay for each about what it would pay for it alone.

[Step 12](../spec/steps/12-session.md) has the rules that both portals follow. This page is about how this
implementation finds what they ask of it next.

## What is kept

The *book* ([`stream.rs`](../portal/src/stream.rs)) holds each stream that isn't done, behind one lock. The
application's handles change it, and so does the pipe. Beside the streams it keeps:

- **`due`:** the streams that changed, or that a request came for, since the last pass.
- **Totals:** how many streams count against each opener's `stream_limit`, how many the application holds, and how many
  have something of this side's that hasn't arrived.
- **Who waits:** for a stream of the peer's, for room to open one, for room in the session's window, and for one stream
  to be done.

## A stream from first to last

```mermaid
stateDiagram-v2
    direction LR
    state "In the book" as live
    state "Its request answered" as answered
    [*] --> live : opened here, or it arrived
    live --> live : a change makes it due,<br/>and a pass sends what it owes
    live --> done : each end acknowledged,<br/>or a reset each way
    done --> answered : a request that comes late<br/>makes it due once more
    answered --> [*]
```

A pass does this, for the streams that are due:

1. It moves those that are done out of the book, and wakes whoever waited for each.
2. It asks for a request on each tunnel that has none for the stream.
3. It sends what the stream owes on each request: an acknowledgement on every tunnel, and bytes and their end on the
   *current* one.
4. It does the first and third again for those which that made done.

A tunnel that has just come to carry the session has heard of no stream, and one that has just become the current has
sent none of this side's bytes. The next pass visits every stream for either.

## Changing it

- **Whatever changes a stream puts it in `due`.** `Book::change` gives a stream to be changed and does that. A stream
  that changes otherwise waits until something else happens to it.
- **Something new that a stream can owe** is sent in `Pipe::serve`, and checked in `Pipe::check`.
- **Something new that is counted** goes in `Tally`, and a pass brings the total up to date.
- **One that waits gives up its place as it is dropped,** so waiting again and again leaves nothing behind.

In the unit tests, every pass first checks each stream that isn't due: it has a request on each tunnel, and nothing
unsaid on any. It then compares the totals with a count of every stream. A forgotten step fails there, in whichever test
comes across it.
