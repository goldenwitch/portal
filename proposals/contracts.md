# Proposal: contracts

Status: draft of intentions and outcomes. It names no mechanism yet: the
mechanism comes once these are agreed, and is judged by them.

## Purpose

A portal carries a byte stream between two members of a group. Contracts let
those members speak a protocol instead: typed conversations that their
community and their group agreed on when they were minted, carried as
[extensions](../spec/extensions.md). Contracts are an
[extension layer](../spec/vocabulary.md#objects): built on Portal, using only
what a `PortalKey` and a session expose, and optional for every portal.

## What it is for

Two protocols show what contracts are for. Each lives with the project that
needs it; here they show the range a contract has to cover.

- **Remote control.** A member at a desk runs programs on a machine it has
  just booted into a minimal system, watches their output as it comes, works
  in an interactive session, stops what hangs, and moves files both ways,
  while several of these run at once.
- **Remote screen.** A member shows its screen to another, which sends input
  back. Frames are large and only the newest one matters; input is small and
  cannot wait.

They differ in almost every way that matters to a protocol: one is many
structured conversations, the other two continuous streams; one cares about
every byte, the other only about the latest. A layer that serves both well
serves protocols of every shape.

## Outcomes

Each outcome comes with how it is shown. An outcome is met when its
demonstration passes, and the demonstrations use protocols of their own,
unlike either use case, so what they show is the layer and not a protocol.

### Agreement

Every member of a group speaks exactly the protocol its community and group
agreed on, and a contract means one thing however it is written.

*Shown by:* members whose contracts differ never converse; two spellings of
the same contract are the same contract.

### Typed

Application code sends and receives its own types, and learns of any mismatch
with the contract before a single byte moves.

*Shown by:* a handler whose types match its contract runs; one whose types
differ is refused when it is registered.

### Extensible

A new way of conversing, whatever its shape, is written in a contract, and the
same runtime carries it.

*Shown by:* a protocol introduced only in a contract, with a pattern of
exchange no earlier demonstration used, runs end to end on an unchanged
runtime.

### Bounded

Everything a peer can make a member hold, and every message's size, follows
from the contract, and a member reads its peer's messages whatever its own
application is doing.

*Shown by:* the bound a contract implies is computed before a session starts,
and a peer that sends as much as it can, as fast as it can, never takes a
member past it; a member whose handlers are all busy still reads every
message.

### Responsive

Small messages arrive promptly while bulk data flows.

*Shown by:* a small message sent during a transfer that fills the pipe arrives
within a bound that does not grow with the transfer.

### Current

Where only the newest value matters, the receiver gets the newest, and stale
values make way for it.

*Shown by:* a receiver slower than its sender sees the latest value each time
it takes one, and never a backlog.

### Complete

Every conversation ends exactly once, in a way both sides know: finished,
failed with a reason, or cancelled by either side. A member that closes
finishes what it started.

*Shown by:* every conversation in every demonstration reaches one end on both
sides, including when a handler fails or the peer cancels; after a close,
nothing is left open on either side.

### Resilient

Conversations outlive the paths that carry them.

*Shown by:* conversations in flight when a path is lost continue, without loss
or repetition, once the portal finds its peer again.

### Scoped

A community sets what its groups' protocols may do and how much they may ask
of a member, and each group chooses its protocol within that.

*Shown by:* a group contract within its community's runs; one beyond it is
known not to fit before any member uses it.

## How the work proceeds

- The mechanism is designed to reach every outcome, and each design choice
  names the outcomes it serves.
- The demonstrations are written first and stay as written, so progress is
  measured against the outcomes themselves.
- When an outcome is hard to reach, the difficulty, the options, and what each
  would cost come back for a decision, and any change to an outcome is made
  here, in this document.
- Protocols such as the two above are built in their own projects against the
  layer's published interface, and what they need is stated here in the terms
  of these outcomes.
