# Step 14: Retire and close

Runtime `Portal`s, publications, and tunnels end, and their runtime resources
are released. The secret `portal.key` file remains unchanged.

## Who

The catcher and the pitcher.

## Settings

| Setting | Used for |
| --- | --- |
| `publication_lifetime_seconds` | Publication expiry |

## Requirements

**Publications**

- A publication retires at expiry, on `PublicationHandle::retire` or the
  session's `retire`, when its final owner drops, or on portal replacement.
- Retirement stops emission and closes pending negotiations that use the
  publication. Ready connections keep their own deadlines.
- Process restart begins with an empty registry and fresh publication nonces.

**Portal replacement**

- Opening a replacement `Portal` from a new `portal.key` closes the previous
  Portal's sessions and retires its publications.
- The runtime owner tracks whether each `Portal` is active or retired.
  Publication registration, promotion to ready, and action release are
  serialized with retirement, and each requires its `Portal` to be
  active at its own commit point. A retained `Arc` keeps memory alive but
  grants no authority.
- After retirement, pending handshakes are cancelled and established
  connections are closed. An action released earlier may still be executing;
  cancelling it is the application's choice.
- A deployment's protected local storage owns update authorization and
  rollback resistance.

**Close**

- `close` retires the session's publications, releases the active tunnel,
  sends a normal QUIC close for either role, waits for transport shutdown, and
  leaves the session closed. A second `close` does nothing.
- `finish` closes a role's connection normally and waits for shutdown.
- Closing a catcher session does not change its provider's poll schedule
  ([step 7](07-poll.md)).
- On failure or close, the implementation drops connection-private signing and
  exporter/MAC key references and clears mutable secret buffers where
  supported. Memory-erasure claims require evidence about library-owned copies
  and allocator behavior.
