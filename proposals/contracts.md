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
- **B. What the library holds to.** One foundation that holds for any contract
  the library accepts, and guarantees that a protocol, an application, or a
  community opts into.

The library accepts a contract that is in canonical form, whose state
machines each meet the condition in the foundation, and that passes *Fit*.

The design problem lies between the two parts. The more a contract can say,
the harder it is to keep B true for each thing it says. The mechanism draws
that line, and is judged by both parts: A has to cover what the two protocols
above need to say, and B has to hold for anything A lets a contract say.

Each outcome states what holds and under which conditions, and comes with the
demonstration that shows it. An outcome is met when its demonstration passes.
The demonstrations use protocols written for them, unlike either use case, so
that what they test is the library.

## A. What a protocol can say

The demonstrations in this part show contrasting choices, each running on the
same runtime, unchanged between them.

### State machines

A protocol writes each kind of conversation it has as a state machine: its
states, which side may send which message in each state, which state each
message leads to, and which states are ends. An end can be finishing, failing
with one of the reasons the protocol names, or being cancelled, and the
machine says which side may reach each end from which states.

*Shown by:* a fire-and-forget conversation, which ends for its sender once the
message is sent and for its receiver once it arrives; and a request whose
answer is acknowledged, so that both sides end knowing the outcome. Also, a
conversation either side may cancel and one neither may; an attempt to cancel
the second is refused before anything is sent.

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

*Shown by:* a superseding stream and a stream that keeps each value, side by
side; a receiver slower than its sender gets the most recent arrived value
from the first each time it takes one, and each value from the second, in
order.

### Sizes and limits

A protocol can say how large each value it carries may be, and how many
conversations of each kind may be open at once.

*Shown by:* two protocols with different sizes and limits; each side keeps to
them, and what *Capped* computes follows from them.

### Ceilings

A community contract can say what the group contracts in its community may
say, and which guarantees of part B they must hold: the state machines,
pacing, precedence, and limits they may choose from, how much a protocol may
ask a member to hold, and, for instance, that each protocol in the community
is *Capped*.

*Shown by:* group contracts in one community, within and past its ceiling;
see *Fit*.

## B. What the library holds to

The demonstrations in this part run across the protocols of part A, and
against a peer written to break the contract.

### Foundation: locally bounded to an agreed-upon state machine

Each conversation follows a state machine its protocol defines, fixed when
the community and group were minted, so both members hold the same one. A
contract has one canonical form, so two contracts that differ only in how they
are written are the same contract.

Each side tracks its own position in that machine from what it has itself
sent and received, and the two positions may differ while messages are in
flight. Neither side sends or accepts a message the machine does not allow
from its position, and a side that receives one detects it from its own
position, without the peer's help. What the two sides agree on is fixed by
the contracts before the session; nothing more is agreed during it.

The library accepts a machine only if an end can be reached from each of its
states. It adds *lost* to each machine, reachable from each state that is not
an end, for when the portal breaks: neither side can then know whether the
other acted on what it last sent, and lost says so rather than guessing. So
on each side, each conversation ends once, at an end its machine defines or as
lost. A member that closes starts no new conversations and lets those already
open on its side end.

The runtime carries what the contract says: its pacing, precedence, and
supersession. Within a conversation, messages arrive in the order they were
sent, except where the contract says its values supersede one another.

*Shown by:*

- two members holding different group contracts do not exchange messages,
  and two writings of one contract have the same canonical form;
- each demonstration of part A measures the behavior its contract says, and
  finds it;
- each way the peer written to break the contract breaks it is detected by
  the member it sends to;
- a machine with a state from which no end can be reached is not accepted;
- across the demonstrations, each conversation reaches one end on each side,
  including when a handler fails, when the peer cancels, and when the portal
  breaks; after both sides close, no conversation is open on either side.

### Opt-in guarantees

A guarantee in this section holds where it is opted into, and the library
reports, for each contract, which of them it holds and, for each it does not,
why.

#### Capped

Opted into by a protocol. From a capped contract, a member can compute two
numbers before a session starts: the largest message it can receive, and the
most memory a peer can make it hold for the session. A member keeps reading
its peer's messages while its handlers are busy, and what waits for a handler
counts toward that memory.

*Shown by:* for each capped protocol of part A, the numbers are computed
before the session; the peer written to break the contract, sending as fast as
it can, does not take the member past them; a member whose handlers are all
busy goes on reading messages. A protocol with a conversation that has no
pacing is reported as not capped, naming that conversation.

#### Typed

Opted into by an application, for the handlers and senders it creates.
Application code sends and receives values of its own types, and a mismatch
between those types and the contract is reported when the handler or sender
is created, before the session carries a message for it. An application that
does not opt in works with the contract's values directly.

*Shown by:* a typed handler whose types match its contract is accepted and
runs; one whose types do not match is refused when it is registered; an
untyped handler receives the same messages as values.

#### Resilient

Opted into by a protocol, for each kind of conversation. When the portal
loses its path and finds its peer again within its `rejoin_budget_seconds`,
the resilient conversations in flight continue, without loss or repetition of
their messages. A conversation that is not resilient ends as lost when the
path is lost.

*Shown by:* when the demonstration severs the path, resilient conversations
continue to their ends with the same messages they would have had otherwise,
and the others end as lost.

#### Fit

Opted into by a community, through its ceiling. A group contract is checked
against its community's ceiling before members use it, and one that says more
than the ceiling allows, or does not hold a guarantee the ceiling requires,
fails that check.

*Shown by:* a group contract within its ceiling passes the check and runs; one
past it fails the check, which names the part of the ceiling it exceeds; one
missing a required guarantee fails it, naming the guarantee and why the
contract does not hold it.

### Composition

A contract is composed of its kinds of conversation, which share one pipe and
one member's memory. A contract holds an opt-in guarantee when each of its
parts holds it, so a guarantee one part goes without is reported as missing
for the contract, with the part that goes without it.

*Shown by:* a contract composed of a capped part and a part without pacing is
reported as not capped, naming the second part; removing that part makes the
contract capped.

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
