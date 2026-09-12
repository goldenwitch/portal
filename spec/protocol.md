# Protocol specification

This document owns the boundary between the wake plane and the tunnel plane. It is intentionally not a wire specification yet.

## Wake plane

The wake plane is a shared posting board that is:

- encrypted at the content level;
- anonymously accessible to observers and posters;
- watched by nodes that are looking for a relevant wake;
- separate from the point-to-point rescue tunnel.

The board is a rendezvous surface. It should not carry the tunnel session or become an always-open substitute for the tunnel. The intended movement rule is that the board changes when nodes are moving through a rendezvous; the mechanism is deliberately open.

## Tunnel plane

The tunnel is established separately after a node recognizes a valid wake. Its priority order is:

1. QUIC;
2. HTTP/3 over QUIC;
3. gRPC as the preferred application layer over that stack.

This order is a research and compromise rule. We do not remove HTTP/3 or QUIC because a library has not yet been investigated. If a temporary compromise is required, the application layer gives first; the transport priority remains intact.

## Wake-to-tunnel boundary

The eventual handoff has only this shape for now:

1. The operator causes a wake-related board change.
2. The endpoint recognizes the relevant encrypted wake without learning an anonymous observer's identity.
3. The wake supplies enough rendezvous information for the two roles to attempt a separate point-to-point tunnel.
4. The tunnel establishes its own identity and authorization.
5. The application protocol is selected after the QUIC and HTTP/3 research gate.

No wake envelope, polling model, frame count, cadence, cryptographic algorithm, or gRPC service method is binding yet.

## Open questions

- What does a board post contain, and how does a node recognize relevance?
- What does "anonymous access" mean for reading, posting, and proving authority?
- Does the board carry a rendezvous address, a one-time capability, or only a movement signal?
- How is the board kept from becoming the tunnel?
- How is the tunnel bound to the wake without making wake possession equal tunnel authorization?
- What QUIC, HTTP/3, and gRPC implementation combination satisfies the priority order?