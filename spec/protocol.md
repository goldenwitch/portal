# Protocol specification

This document defines the conceptual boundary between the wake plane and the tunnel plane. Wire representation grows from this boundary.

## Wake plane

The wake plane is a shared posting board that is:

- encrypted at the content level;
- anonymously accessible to observers and posters;
- watched by nodes that are looking for a relevant wake;
- connected to the point-to-point rescue tunnel through a rendezvous handoff.

The board is a rendezvous surface carrying encrypted movement and wake information. The tunnel carries the rescue session after rendezvous. Board activity expresses nodes moving through a rendezvous; its mechanism remains an open design layer.

## Tunnel plane

The tunnel is established separately after a node recognizes a valid wake. Its priority order is:

1. QUIC;
2. HTTP/3 over QUIC;
3. gRPC as the preferred application layer over that stack.

This order is a research and compromise rule. Research establishes the QUIC and HTTP/3 foundation first. A temporary compromise begins at the application layer while the transport priority remains intact.

## Wake-to-tunnel boundary

The eventual handoff has only this shape for now:

1. The operator causes a wake-related board change.
2. The endpoint recognizes the relevant encrypted wake while preserving anonymous observation.
3. The wake supplies enough rendezvous information for the two roles to attempt a separate point-to-point tunnel.
4. The tunnel establishes its own identity and authorization.
5. The application protocol is selected after the QUIC and HTTP/3 research gate.

Wake fields, polling, cadence, cryptographic construction, and gRPC service methods are later layers on this handoff.

## Open questions

- What does a board post contain, and how does a node recognize relevance?
- What does "anonymous access" mean for reading, posting, and proving authority?
- Does the board carry a rendezvous address, a one-time capability, or only a movement signal?
- How is the board kept from becoming the tunnel?
- How is the tunnel bound to the wake while keeping wake recognition and tunnel authorization distinct?
- What QUIC, HTTP/3, and gRPC implementation combination satisfies the priority order?