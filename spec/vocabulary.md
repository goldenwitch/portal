# Portal Vocabulary

This is the canonical vocabulary for Portal lifecycle and board announcement
contracts.

## Handoffs

- **Local publication handoff**: `announce` dispatches a local
  `RendezvousContext` to the board in parallel and completes at the dispatch
  boundary. Runtime-owned execution carries the writes through completion;
  per-write outcomes are publication telemetry. `Announced` records this
  handoff.
- **Peer handoff**: `discover` produces the peer `RendezvousContext` used by
  client connection.
- **Active tunnel handoff**: `connect` or `accept` produces the active client
  or server tunnel used by request operations. `close` completes the tunnel
  lifecycle.

The local and peer handoffs are independent and may coexist. Each operation
owns one handoff boundary and passes its result to the next operation.

## State

`PortalSessionState` is a compatibility summary with the variants `Ready`,
`Announced`, `Discovered`, `Connected(Client | Server)`, and `Closed`.
Phase-owned handoffs carry operational authority.

## Terms

- **Dispatch boundary**: the point at which all intended board writes have
  been launched in parallel.
- **Fire-and-forget**: runtime-owned execution launched at the dispatch
  boundary, with write outcomes retained as telemetry.
- **Handoff**: phase-owned data transferred to the operation that follows it.
- **Telemetry**: per-write or per-attempt outcome data that supports
  observation and diagnosis.
- **Test watchdog**: an external failure supervisor around an explicit async
  state; explicit signals establish success, while the watchdog reports a
  stalled state.
