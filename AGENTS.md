# Portal
Portal is a library that enables point to point peer tunneling without needing to announce your identity publicly.

Prefer reading files yourself.

## Hard Invariants
- Tunneling MUST be http/3 over QUIC.
- Discovery of peers MUST be done via the Board
- Boards MUST randomly select a slot when executing a "write" operation.
- Boards have a strict contract:
    A. Write a provided single fixed size packet to a slot at random.
    B. Read all of the slots the board has.
- Boards MUST support access from clients that do not provide their identity
- When attempting to discover a peer, portals SHOULD perform all of the rendezvouz operations in parallel.
- When starting up the tunnel, clock agreement MUST be negotiated as an offset, and that mutual offset SHOULD be valid for the rest of the tunnel's life.
- Each portal MUST have a verifiable hash.
- Portals MUST require a quorum of less than or equal to 1/4th of the slots that boards have.
- Boards MUST have >= 16 slots.
- Portals MUST attempt quorum with >= 16 boards.