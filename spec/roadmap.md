# Implementation roadmap

The order is intentionally sparse: close the plane and transport decisions before filling in protocol or consumer details.

## Phase 0: orientation and research

- create the `portal` library skeleton and its flat public boundary;
- describe the wake-board plane and tunnel plane without fixing their wire formats;
- research QUIC, HTTP/3, and gRPC support on desktop and musl in that order;
- record any compromise as a decision rather than allowing library availability to decide silently.

## Phase 1: desktop plane separation

- build two thin desktop consumers over `portal`;
- let them observe/use the wake board separately from the tunnel;
- prove that a recognized wake leads to a separate point-to-point tunnel attempt;
- leave diagnostics and repair operations out of this proof.

## Phase 2: transport stack

- prove QUIC;
- prove HTTP/3 over QUIC;
- add gRPC as the preferred application layer if the research gate supports it;
- if gRPC is temporarily compromised, preserve the lower layers and record the replacement.

## Phase 3: musl runtime

Compile the same library boundary for the first musl target and identify the platform adapters required by the rescue environment.

## Phase 4: GRUB endpoint

Choose the first boot and network scope, then package the library with a rescue kernel, initramfs, and GRUB path.

## Phase 5: consumer experience

Only after the wake and tunnel decisions are closed, define the end-to-end operator workflow, diagnostics, authorization, and repair operations.

## Out of scope until the skeleton is closed

- detailed wake fields or cadence;
- cryptographic algorithm selection;
- final gRPC service methods;
- public relay or discovery infrastructure;
- unrestricted shell or disk mutation;
- additional architectures.