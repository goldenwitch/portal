# Implementation style

Portal lowers state-space entropy by making the valid path easy to construct and the invalid path difficult to express.

## Public shape

- `portal` is the application boundary. Public callers import from the crate root.
- Internal modules carry Portal transport, board, and codec detail behind that boundary.
- Public types describe Portal lifecycle, phases, profiles, capabilities, reports, and errors in the language of the Portal product.
- Backend types stay behind adapter traits and protocol-owned types.

## State shape

- Private fields represent states created by the owning constructor or transition.
- Constructors validate input at the boundary and return `Result` or `Option` when construction can fail.
- Enums and typestate express lifecycle phases; transitions return the next valid state.
- Providers return validated contexts; phase objects consume the previous phase to advance the conversation.
- `Option` represents an expected absence; `Result` represents an operation that can fail.
- Raw bytes enter through named codec boundaries and become owned protocol types before application code handles them.
- Reports expose observations from completed operations and are assembled by their owning operations.

## Genericity

- Product transport belongs to `portal`: board reads and writes, quorum polling,
    QUIC/TLS, HTTP/3, and tunnel lifecycle are part of the product boundary.
- Filesystem, process, network, and platform integration stay outside `portal`.
- Protocol profiles express interaction meaning.
- Protocol hints select compiled profiles; they do not carry schemas or code.
- Board and transport adapters move protocol material.
- Fixtures supply deterministic implementations for proof.
- Generic boundaries remain represented by protocol profiles and hints as concrete profiles evolve.

## Proof and change size

- Each change adds one primary behavior and one focused check.
- Tests name the behavior they prove and include the loss or failure path that gives the rung its meaning.
- Formatting, compiler lints, and tests run before a rung moves to review.

## Tooling baseline

- Rustfmt is canonical for Rust formatting.
- Workspace lints forbid unsafe code and keep Clippy warnings visible.
