# Step 14: Retire and close

Publications, profile snapshots, and tunnels end, and their resources are
released.

## Who

The catcher and the pitcher.

## Settings

| Setting | Scope | Used for |
| --- | --- | --- |
| `publication_lifetime_seconds` | Local | Publication expiry |

## Requirements

**Publications**

- A publication retires at expiry, on `PublicationHandle::retire` or the
  session's `retire`, when its final owner drops, or on profile replacement.
- Retirement stops emission and closes pending negotiations that use the
  publication. Ready connections keep their own deadlines.
- Process restart begins with an empty registry and fresh publication nonces.

**Profile replacement**

- Installing a replacement profile snapshot closes the sessions and retires the
  publications that use the replaced snapshot. Removing a grant takes effect
  through that operation.
- The runtime owner tracks whether each snapshot is active or retired.
  Publication registration, promotion to ready, and action release are
  serialized with retirement, and each requires its snapshot to be active at
  its own commit point. A retained `Arc` keeps memory alive but grants no
  authority.
- After retirement, pending handshakes are cancelled and established
  connections are closed. An action released earlier may still be executing;
  cancelling it is the application's choice.
- A deployment's protected local provisioning mechanism owns update
  authorization and rollback resistance.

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

## Source

Not covered by the proposals.
