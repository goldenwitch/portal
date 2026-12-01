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
screen needs its latest frame. A layer meant to be general has to serve both.

## Outcomes

Each outcome states what holds and under which conditions, and comes with the
demonstration that shows it. An outcome is met when its demonstration passes.
The demonstrations use protocols written for them, unlike either use case, so
that what they test is the layer.

### Agreement

Members of a group exchange messages under the protocol their community and
group contracts define. A contract has one canonical form, so two contracts
that differ only in how they are written are the same contract.

*Shown by:* two members holding different group contracts do not exchange
messages; two writings of one contract have the same canonical form.

### Typed

Application code sends and receives values of its own types. A mismatch
between those types and the contract is reported when the handler or sender
is created, before the session carries a message for it.

*Shown by:* a handler whose types match its contract is accepted and runs; a
handler whose types do not match is refused when it is registered.

### Extensible

A pattern of conversation is defined in a contract, and the runtime carries it
without changes to the runtime. The mechanism states which patterns the
contract format can express, and those include at least the patterns the
demonstrations use.

*Shown by:* a protocol defined in a contract and nowhere in the runtime's
code, using a pattern no earlier demonstration used, runs end to end on the
runtime as it was before that protocol existed.

### Bounded

From a contract, a member can compute two numbers before a session starts:
the largest message it can receive, and the most memory a peer can make it
hold for the session. A member keeps reading its peer's messages while its
handlers are busy, and what waits for a handler counts toward that memory
bound.

*Shown by:* the bound is computed from the contract before the session; a peer
that sends as fast as the contract allows does not take the member past it;
a member whose handlers are all busy goes on reading messages.

### Responsive

A small message sent while bulk data is flowing waits behind at most a fixed
amount of that bulk data, set by the contract, however large the transfer is.

*Shown by:* a small message sent during a transfer that keeps the pipe full
arrives after no more than the contract's amount of the transfer's data.

### Current

A contract can declare a stream whose values replace one another. When the
receiver takes a value from such a stream, it gets the most recent value that
has arrived, and older values it has not taken are discarded.

*Shown by:* a receiver slower than its sender gets the most recent arrived
value each time it takes one, and the number of values held for it stays the
same however fast the sender sends.

### Complete

A conversation ends once, in one of three ways: finished, failed with a
reason, or cancelled by either side, and both sides learn which. If the portal
breaks, its open conversations end as failed. A member that closes starts no
new conversations and lets those already open end.

*Shown by:* in the demonstrations, each conversation reaches one end on both
sides, including when a handler fails and when the peer cancels; after both
sides close, no conversation is open on either side.

### Resilient

When the portal loses its path and finds its peer again within its
`rejoin_budget_seconds`, the conversations in flight continue, without loss or
repetition of their messages.

*Shown by:* conversations in flight when the demonstration severs the path
continue to their ends with the same messages they would have had otherwise.

### Scoped

A community contract sets limits on what the group contracts in its community
may define, including how much a protocol may ask a member to hold. A group
contract is checked against its community's before members use it, and one
outside those limits is rejected by that check.

*Shown by:* a group contract within its community's limits passes the check
and runs; one outside them fails the check, which names the limit it exceeds.

## How the work proceeds

- The mechanism is designed to reach these outcomes, and each design choice
  names the outcomes it serves.
- The demonstrations are written first. They change when this document does.
- When an outcome is hard to reach, the difficulty, the options, and what each
  would cost come back for a decision, and a change to an outcome is made
  here.
- Protocols such as the two above are built in their own projects, against
  the layer's published interface. What one needs from the layer is stated
  here in terms of these outcomes.
