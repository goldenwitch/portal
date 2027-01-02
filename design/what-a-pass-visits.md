# What a pass visits

A portal runs its session in one task, the *pipe* ([`pipe.rs`](../portal/src/pipe.rs)). Each time something happens,
the pipe makes a *pass*, which sends whatever is owed on the tunnels. A pass visits the streams that changed since the
last one, so its cost follows from what happened and not from how many streams are open. An application can then try
many things at once, each on a stream of its own, and pay for each about what it would pay for it alone.

[Step 12](../spec/steps/12-session.md) has the rules that both portals follow. This page is about how this
implementation finds what they ask of it next.

## Where a stream is

The *book* ([`book.rs`](../portal/src/book.rs)) holds each stream that isn't done, behind one lock. Where a stream is on
this side is one value there, which has the parts that there are at that point and no others.

```mermaid
stateDiagram-v2
    direction LR
    state "Live" as live
    state "Reset" as reset
    state "Done" as done
    [*] --> live : opened here,<br/>or it arrived
    [*] --> reset : it arrived after<br/>this side closed the session
    live --> done : each end acknowledged,<br/>or the peer resets it
    live --> reset : this side resets it
    reset --> done : the peer resets it too, or sends its last<br/>acknowledgement, if only that was left
    done --> [*] : a pass<br/>moves it out
```

A live stream has two halves. The end of this side's goes one way: *open*, *ended* by the application, *sent* to the
peer, *acknowledged* by it. A stream that is reset has its code, since nothing more is read or
written, and whether only the peer's last acknowledgement was left: this side had sent its end and
acknowledged the peer's. The peer can be done with such a stream, and then that acknowledgement is all that comes.

If the session ends first, a stream stays where it is, and its handles are told that it is unfinished.

What the book keeps of a stream after it is done is how it ended, which answers a request that comes late.

## What follows from a change

A stream changes in one way, `Book::update`. That compares the stream before and after, and does what follows:

- **It keeps the totals:** how many streams count against each opener's `stream_limit`, how many the application holds,
  how many have something of this side's that hasn't arrived, and how much is unacknowledged.
- **It wakes those who wait for it:** its reader when more arrived or no more will, its writer when the peer acknowledged
  some or no more can be written, and the writers that wait for the session's window when there is room in it, in the
  order that they came.
- **It ends the stream** once each end is acknowledged.

The parts of a stream are private to `book.rs`. The application's handles and the pipe reach them through
`Book::change`, which also puts the stream in `due`, the list of those for the next pass. A pass tells the book what it
sent of a stream with `Book::sent`, which doesn't.

## A pass

For the streams that are due, a pass:

1. moves those that are done out of the book, and wakes whoever waited for that;
2. opens a request, or asks the peer for one, on each tunnel that has none for the stream;
3. sends what the stream owes on each request: an acknowledgement on every tunnel, and bytes and their end on the
   *current* one;
4. does the first and third again for those which that made done.

A tunnel that has just come to carry the session has heard of no stream, and one that has just become the current has
sent none of this side's bytes. The next pass visits every stream for either.

## Changing it

- **A new thing that a stream can have** goes in the value, or the half, that has it.
- **Something new that is counted** goes in `Totals`.
- **Something new that a stream can owe** is sent in `Request::serve`, goes in `Sent` if the stream keeps that it was,
  and is checked in `Pipe::check`. The compiler doesn't ask for the check, and without it a stream that owes this and
  isn't due goes unnoticed.
- **What waits doesn't pile up.** A stream has one place for its reader and one for its writer. One that waits for
  something else gives up its place as it is dropped.

In the unit tests, every pass first checks each stream that isn't due: it has a request on each tunnel, and nothing
unsaid on any. It also compares the totals with a count of every stream, and checks that no one waits for what is there.
