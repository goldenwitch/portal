# Proposal: contracts

Status: draft of intentions and outcomes, grounded in prior art. It names no
mechanism yet: the mechanism comes once these are agreed, and is judged by
them.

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

## Building on prior art

Contracts are a two-party instance of session types: a protocol both sides
hold, each side's view of it, and a check that each side keeps to its view.
Where the literature has settled a question, contracts adopt its definitions
and results, and an outcome below names the result it rests on. Where the
literature has nothing, the outcome says so, and contracts owe their own
argument for it. The survey behind these choices, with definitions and
theorems cited by number, is
[reports/Multiparty session types survey 2.md](../reports/Multiparty%20session%20types%20survey%202.md).

What prior art settles for contracts:

- **One sender per state.** Two peers that each follow their view of one
  shared state machine, where each state has one side that may send and the
  messages leaving a state have distinct labels, have no deadlocks, no orphan
  messages, and no unexpected receptions, even while messages are in flight
  and their positions differ (Deniélou and Yoshida, ICALP 2013, Theorems 3.1,
  4.1, 4.3: such machines are *basic*). Messages in flight then travel one way
  at a time (Stutz and Zufferey 2022, Theorem 3). A state from which both
  sides may send is where these results stop, and implementing a protocol
  never needs one (Li, Stutz, Wies, Zufferey, CAV 2023, Corollary 5.5).
- **Signals the other side may send from any state stay outside the
  conversation machine.** Cancellation in the calculi that model it is a marker the other
  side's next action meets, not a message in the protocol (Mostrous and
  Vasconcelos, Affine Sessions; Lagaillardie, Neykova, Yoshida, ECOOP 2022).
  Credit, cancellation, failure reasons, and supersession are of this kind,
  so they belong to a connection-level layer beside the conversations, with
  invariants taken from the specifications that define them: credit that only
  grows and is settled on cancellation (RFC 9000 §4), cumulative demand
  (RSocket `REQUEST_N`; Reactive Streams), and a dropped message never leaving
  its receiver waiting (RFC 3758, rule G1).
- **End reachability is CFSM liveness.** "An end can be reached from each
  state" is the liveness of Deniélou and Yoshida's Definition 2.4, equivalent
  to fair termination (Padovani and Zavattaro, ECOOP 2025, Theorem 4). It is
  checked on the machine without the library's *lost* end, which is reachable
  from each state and would make the check pass for any machine.
- **Lost is declared, not observed.** A delayed message cannot be told from a
  lost one, so the end of a connection is decided by a timeout policy (Le Brun
  and Dardha, MAGπ, ESOP 2023), and a side that reaches lost cannot know
  whether its last message was acted on. Lost corresponds to the crash
  branches of crash-stop session types (Barwell, Hou, Yoshida, Zhou, LMCS
  2025).
- **A violation ends the conversation.** A monitor that drops a bad message
  and keeps waiting gives safety but lets a hostile peer stall the honest side
  (Bocchi et al., TCS 2017); one that turns the violation into a signal ends
  it (van den Heuvel, Pérez, Dobre 2023). Contracts take the second.
- **Message bounds are computable.** The most messages one direction can hold
  follows from the protocol in polynomial time (Deniélou and Yoshida, CONCUR
  2010), and is a bound over each schedule, not one that some schedule meets.
- **Agreement is equality.** Both sides hold the same contract, so checking it
  is an equality of canonical forms. Where one protocol is checked against
  another, synchronous subtyping is decidable in O(n²) and precise for safety
  (Udomsrirungruang and Yoshida; Ghilezan et al. 2019), and fair subtyping
  keeps liveness (Ciccone and Padovani 2022); asynchronous subtyping is
  undecidable even for two parties, and contracts do not use it.
- **Safety composes; liveness is checked on the whole.** Conversations that
  are each safe are safe together, but conversations that each make progress
  can deadlock together (Coppo, Dezani-Ciancaglini, Yoshida, Padovani, MSCS
  2016; Barbanera, Lanese, Tuosto, ICE 2022, Example 5.4).
- **The stream outlives its paths.** Portal's session carries one ordered
  stream across tunnels without loss or repetition within its
  `rejoin_budget_seconds` (Step 12), so the conversations see one ordered
  channel, the setting the results above assume.
- **In Rust, drop is a protocol event.** Typestate can forbid a wrong move but
  cannot make a conversation finish, because Rust's types are affine. Each
  Rust session-type library had to decide what a dropped endpoint means:
  `sesh` and MultiCrusty make it a cancellation the peer observes (Kokke 2019;
  Lagaillardie et al. 2022), where others panic or report it only at run
  time.

## Two parts

The outcomes come in two parts:

- **A. What a protocol can say.** The choices a contract can express, so that
  each protocol makes its own.
- **B. What the library holds to.** One foundation that holds for any contract
  the library accepts, and guarantees that a protocol, an application, or a
  community opts into.

The library accepts a contract that is in canonical form, whose state
machines each meet the conditions in the foundation, and that passes *Fit*.

The design problem lies between the two parts. The more a contract can say,
the harder it is to keep B true for each thing it says. Prior art draws much
of that line already: part A is shaped so that what a contract says stays
within the results above, and what goes past them is listed under *Beyond
prior art*.

Each outcome states what holds and under which conditions, and comes with the
demonstration that shows it. An outcome is met when its demonstration passes.
The demonstrations use protocols written for them, unlike either use case, so
that what they test is the library.

## A. What a protocol can say

The demonstrations in this part show contrasting choices, each running on the
same runtime, unchanged between them.

### State machines

A protocol writes each kind of conversation it has as a state machine: its
states, which side may send in each state, which messages it may send there
and the state each leads to, and which states are ends. Each state that is not
an end has one side that may send, and the messages leaving a state have
distinct labels. A protocol in which either side may begin writes a message
that decides whose turn it is. An end can be finishing, or failing with one of
the reasons the protocol names.

*Shown by:* a fire-and-forget conversation, which ends for its sender once the
message is sent and for its receiver once it arrives; and a request whose
answer is acknowledged, so that both sides end knowing the outcome. A machine
with a state from which both sides may send is refused when the contract is
checked.

### Cancellation

A protocol can say, for each kind of conversation, which sides may cancel it.
A cancellation is a signal beside the conversation, not a message of its
machine: the other side meets it at its next action. It carries a reason, and
a protocol can distinguish a request its peer did not act on from one its
peer may have acted on, as RSocket's `REJECTED` and `CANCELED` do.

*Shown by:* a conversation either side may cancel and one neither may; an
attempt to cancel the second is refused before anything is sent, and a
cancellation of the first reaches the other side with its reason, including
when the other side was about to send.

### Pacing

A protocol can say, for each kind of conversation, whether the receiver paces
the sender with credit, and how much credit it may grant. Credit is granted by
the receiver, only grows, and is settled when the conversation ends, as in RFC
9000 §4.

*Shown by:* a conversation whose sender may be one message ahead, and one
whose sender may be many ahead; in each, the sender stays within the credit
granted.

### Precedence

A protocol can say how its conversations share the stream: which may overtake
which, and how much of one conversation's data a message of another may wait
behind. Large messages travel in fragments so that others can pass between
them, as RSocket fragments its payloads.

*Shown by:* a protocol whose small messages may overtake its bulk transfers,
and one whose conversations take turns; in the first, a small message sent
while a transfer keeps the stream full waits behind no more than the amount
the contract says, however large the transfer is.

### Supersession

A protocol can say that a stream's values replace one another. Taking a value
from such a stream gives the most recent value that has arrived, or nothing if
none has, and older values not taken are discarded. Supersession is a kind of
stream, not a transition of a conversation's machine, so a discarded value is
never a message the machine was waiting for.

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
say, and which guarantees of part B they must hold: the machines, pacing,
precedence, and limits they may choose from, how much a protocol may ask a
member to hold, and, for instance, that each protocol in the community is
*Capped*. What a ceiling says stays within properties the library can decide.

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
flight. Because each state has one side that may send and distinct labels,
the two sides cannot reach a deadlock, an orphan message, or a message their
position does not expect (Deniélou and Yoshida 2013). Neither side sends or
accepts a message its position does not allow, and a side that receives one
detects it from its own position, without the peer's help, and ends the
conversation with a violation that both sides learn of where the stream still
carries it. What the two sides agree on is fixed by the contracts before the
session; nothing more is agreed during it.

The library accepts a machine only if an end can be reached from each of its
states, checked without *lost*. It adds lost to each machine, reachable from
each state that is not an end, for when the portal breaks or the library's
timeout declares the peer gone: neither side can then know whether the other
acted on what it last sent, and lost says so rather than guessing. So on each
side, each conversation ends once, at an end its machine defines, as
cancelled, as a violation, or as lost. Reaching an end is possible from each
state, and a conversation that keeps choosing to continue may continue; a
protocol that needs its conversations to end writes machines without cycles.
A member that closes starts no new conversations and lets those already open
on its side end.

The runtime carries what the contract says: its cancellation, pacing,
precedence, and supersession. Within a conversation, messages arrive in the
order they were sent.

*Shown by:*

- two members holding different group contracts do not exchange messages,
  and two writings of one contract have the same canonical form;
- each demonstration of part A measures the behavior its contract says, and
  finds it;
- each way the peer written to break the contract breaks it is detected by
  the member it sends to, which ends the conversation;
- a machine with a state from which no end can be reached, checked without
  lost, is not accepted;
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
most memory a peer can make it hold for the session, over each schedule the
contract allows. The message counts follow Deniélou and Yoshida (CONCUR
2010); the byte count weights them by the largest size of each message, which
needs each value to have a largest size. A member keeps reading its peer's
messages while its handlers are busy, and what waits for a handler counts
toward that memory.

*Shown by:* for each capped protocol of part A, the numbers are computed
before the session; the peer written to break the contract, sending as fast as
it can, does not take the member past them; a member whose handlers are all
busy goes on reading messages. A protocol with a conversation that has no
pacing, or a value with no largest size, is reported as not capped, naming it.

#### Typed

Opted into by an application, for the handlers and senders it creates.
Application code sends and receives values of its own types, and a mismatch
between those types and the contract is reported when the handler or sender
is created, before the session carries a message for it. Dropping a handle
before its conversation ends cancels the conversation, and the peer sees the
cancellation. An application that does not opt in works with the contract's
values directly.

*Shown by:* a typed handler whose types match its contract is accepted and
runs; one whose types do not match is refused when it is registered; a handle
dropped mid-conversation, including by a task cancelled while it awaits,
reaches the peer as a cancellation; an untyped handler receives the same
messages as values.

#### Resilient

Opted into by a protocol, for each kind of conversation. When the portal
loses its path and finds its peer again within its `rejoin_budget_seconds`,
the resilient conversations in flight continue, without loss or repetition of
their messages, carried by Portal's session (Step 12). A conversation that is
not resilient ends as lost when the path is lost.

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

A contract is composed of its kinds of conversation, which share one stream
and one member's memory. A contract holds a safety guarantee when each of its
parts holds it. A guarantee about progress or bounds is checked on the
contract as a whole, including how its conversations wait on one another and
share credit and the stream, since parts that each hold it may not hold it
together. A guarantee a contract does not hold is reported with the part, or
the interaction between parts, that keeps it from holding.

*Shown by:* a contract composed of a capped part and a part without pacing is
reported as not capped, naming the second part; two conversations that each
make progress, written to wait on each other, are reported as not making
progress together.

## Beyond prior art

These outcomes go past what the survey found in the literature. Each needs
its own correctness argument, made with the rigor the session-type literature
had to learn: invariants stated over both sides' positions and the messages
in flight, and checks that cannot pass for every machine.

- **A framed byte stream as message channels.** Each result above assumes one
  ordered channel of messages per direction. Contracts frame several
  conversations, fragmented, on one byte stream; that each conversation still
  sees an ordered channel of messages is an argument of contracts' own.
- **The connection-level layer.** Credit, cancellation with reasons, and
  supersession have specifications (RFC 9000, RSocket, RFC 3758) but no
  session-type theory, and their interaction with the conversations' machines
  needs its own invariants.
- **Precedence as a bound.** Prior art treats precedence as advice (RFC 9218);
  *Precedence* promises a bound on how long a message waits.
- **Supersession as intended.** The literature treats discarded messages as
  failures to survive; contracts make them a kind of stream.
- **Byte-level bounds.** The literature bounds messages; *Capped* bounds
  bytes.
- **A ceiling with obligations.** The literature constrains the shape of a
  sub-protocol; a ceiling here also requires guarantees.
- **Cancellation of an async task.** No library or paper analyses a task
  cancelled while it awaits; *Typed* makes it a cancellation the peer sees.

## How the work proceeds

- The mechanism is designed to reach these outcomes. Each design choice names
  the outcomes it serves, the prior art it builds on, and which choices of
  part A it makes expressible.
- The demonstrations are written first. They change when this document does.
- When an outcome is hard to reach, the difficulty, the options, and what each
  would cost come back for a decision, and a change to an outcome is made
  here.
- Protocols such as the two above are built in their own projects, against
  the library's published interface. What one needs to say that part A does
  not yet let it say is added here, as an outcome of part A.
