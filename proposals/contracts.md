# Proposal: contracts

Status: draft of intentions and outcomes. It names no mechanism yet: the
mechanism comes once these are agreed, and is judged by them.

## Purpose

A portal carries a byte stream between two members of a group. Contracts let
those members exchange typed messages in conversations that a protocol
defines, where the protocol is one their community and their group agreed on
when they were minted, carried as [extensions](../spec/extensions.md).
Contracts are an [extension layer](../spec/vocabulary.md#objects), built on
what a `PortalKey` and a session expose. A portal uses contracts when its key
carries a group contract.

The library is a way to write protocols down, and a runtime that carries what
they say. It does not choose how a protocol paces, orders, or ends its
conversations: each protocol says that for itself, and the library holds both
sides to it.

## What it is for

Two protocols show the range contracts are meant to cover. Each belongs to the
project that needs it.

- **Remote control.** A member at a desk runs programs on a machine booted
  into a minimal system, watches their output while they run, works in an
  interactive session, stops a program that hangs, and moves files in both
  directions, with several of these going on at once.
- **Remote screen.** A member shows its screen to another, which sends input
  back. Frames are large, and the viewer wants the most recent one rather than
  older ones it has not yet shown. Input is small, and is expected to arrive
  while frames are in flight.

The two differ in structure, many short conversations against two long
streams, and in what they keep: a file transfer needs all of its bytes, a
screen needs its latest frame. A library meant to be general has to let both
be written down, each as its authors intend.

## Two parts

The outcomes come in two parts:

- **A. What a protocol can say.** The choices a contract can express, so that
  each protocol makes its own.
- **B. What holds for any contract the library accepts.** The guarantees that
  stay true whichever choices a protocol made under A. The library accepts a
  contract that is in canonical form and passes *Fit*.

The design problem lies between them. The more a contract can say, the harder
it is to keep B true for each thing it says. The mechanism draws that line, and is
judged by both parts: A has to cover what the two protocols above need to say,
and B has to hold for anything A lets a contract say.

Each outcome states what holds and under which conditions, and comes with the
demonstration that shows it. An outcome is met when its demonstration passes.
The demonstrations use protocols written for them, unlike either use case, so
that what they test is the library.

## A. What a protocol can say

The demonstrations in this part show contrasting choices, each running on the
same runtime, unchanged between them.

### Shapes

A protocol can say what conversations it has: which messages each carries,
which side sends each, in which order, and how a conversation begins.

*Shown by:* a protocol whose conversations are one request and one reply, and
a protocol whose conversations are a long stream in each direction.

### Pacing

A protocol can say, for each kind of conversation, whether the receiver paces
the sender, and how far ahead of the receiver the sender may get.

*Shown by:* a conversation whose sender may be one message ahead, and one
whose sender may be many ahead; in each, the sender stays within what the
contract says.

### Precedence

A protocol can say how its conversations share the pipe: which may overtake
which, and how much of one conversation's data a message of another may wait
behind.

*Shown by:* a protocol whose small messages may overtake its bulk transfers,
and one whose conversations take turns; in the first, a small message sent
while a transfer keeps the pipe full waits behind no more than the amount the
contract says, however large the transfer is.

### Supersession

A protocol can say that the values of a stream replace one another. When the
receiver takes a value from such a stream, it gets the most recent value that
has arrived, and older values it has not taken are discarded.

*Shown by:* a superseding stream and a stream that keeps every value, side by
side; a receiver slower than its sender gets the most recent arrived value
from the first each time it takes one, and every value from the second, in
order.

### Endings

A protocol can say how each kind of conversation may end, and which side may
end it each way: by finishing, by failing with one of the reasons the protocol
names, or by cancelling.

*Shown by:* a conversation either side may cancel, and one neither side may;
an attempt to cancel the second is refused before anything is sent.

### Sizes and limits

A protocol can say how large each value it carries may be, and how many
conversations of each kind may be open at once.

*Shown by:* two protocols with different sizes and limits; each side keeps to
them, and the bounds of part B follow from them.

### Ceilings

A community contract can say what the group contracts in its community may
say: the shapes, pacing, precedence, and limits they may choose from, and how
much a protocol may ask a member to hold.

*Shown by:* two group contracts in one community, one within its ceiling and
one past it; see *Fit* in part B.

## B. What holds for any contract the library accepts

The demonstrations in this part run across the protocols of part A, and
against a peer written to break the contract.

### Agreement

Members of a group exchange messages under the protocol their community and
group contracts define. A contract has one canonical form, so two contracts
that differ only in how they are written are the same contract.

*Shown by:* two members holding different group contracts do not exchange
messages; two writings of one contract have the same canonical form.

### Fit

A group contract is checked against its community's before members use it,
and one that says more than the community allows fails that check.

*Shown by:* the contract within its ceiling passes the check and runs; the one
past it fails the check, which names the part of the ceiling it exceeds.

### Faithful

What a contract says is what happens. The runtime paces, orders, supersedes,
and ends conversations as the contract says. Within a conversation, messages
arrive in the order they were sent, except where the contract says its values
supersede one another.

*Shown by:* each demonstration of part A measures the behavior its contract
says, and finds it.

### Typed

Application code sends and receives values of its own types. A mismatch
between those types and the contract is reported when the handler or sender
is created, before the session carries a message for it.

*Shown by:* a handler whose types match its contract is accepted and runs; a
handler whose types do not match is refused when it is registered.

### Bounded

From a contract, a member can compute two numbers before a session starts:
the largest message it can receive, and the most memory a peer can make it
hold for the session. A member keeps reading its peer's messages while its
handlers are busy, and what waits for a handler counts toward that memory
bound.

*Shown by:* for each protocol of part A, the bound is computed before the
session; the peer written to break the contract, sending as fast as it can,
does not take the member past it; a member whose handlers are all busy goes on
reading messages.

### Locally enforced

Each rule a member holds its peer to can be checked from what that member has
itself sent and received. No rule depends on the peer's account of its own
state, so what the two sides must agree on is fixed by the contracts before
the session, and nothing more is agreed during it. A
member that receives something its contract does not allow detects it without
the peer's help.

*Shown by:* each way the peer written to break the contract breaks it is
detected by the member it sends to.

### Complete

A conversation ends once, and both sides learn how: finished, failed with one
of the protocol's reasons, or cancelled. If the portal breaks, its open
conversations end as lost: neither side can know whether the other acted on
what it last sent, and lost says so rather than guessing. A member that
closes starts no new conversations and lets those already open end.

*Shown by:* across the demonstrations, each conversation reaches one end on
both sides, including when a handler fails, when the peer cancels, and when
the portal breaks; after both sides close, no conversation is open on either
side.

### Resilient

When the portal loses its path and finds its peer again within its
`rejoin_budget_seconds`, the conversations in flight continue, without loss or
repetition of their messages.

*Shown by:* conversations in flight when the demonstration severs the path
continue to their ends with the same messages they would have had otherwise.

## How the work proceeds

- The mechanism is designed to reach these outcomes. Each design choice names
  the outcomes it serves, and says which choices of part A it makes
  expressible.
- The demonstrations are written first. They change when this document does.
- When an outcome is hard to reach, the difficulty, the options, and what each
  would cost come back for a decision, and a change to an outcome is made
  here.
- Protocols such as the two above are built in their own projects, against
  the library's published interface. What one needs to say that part A does
  not yet let it say is added here, as an outcome of part A.
