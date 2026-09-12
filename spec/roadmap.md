# Implementation roadmap

The order is intentionally sparse: close the plane and transport decisions before filling in protocol or consumer details.

## Phase 0: orientation and research

- create the `portal` library skeleton and its flat public boundary;
- describe the wake-board plane and tunnel plane at the conceptual level, with wire formats following;
- research QUIC, HTTP/3, and gRPC support on desktop and musl in that order;
- record any compromise as a decision rather than allowing library availability to decide silently.

## Phase 1: desktop plane separation

- build two thin desktop consumers over `portal`;
- let them observe/use the wake board separately from the tunnel;
- prove that a recognized wake leads to a separate point-to-point tunnel attempt;
- establish the wake and tunnel lifecycle first, with diagnostic and repair layers following.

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

Once the wake and tunnel decisions settle, add the end-to-end operator workflow, diagnostics, authorization, and repair operations.

## Later layers

- detailed wake fields and cadence;
- cryptographic construction;
- gRPC service methods;
- relay and discovery infrastructure;
- shell and disk repair capabilities;
- additional architectures.