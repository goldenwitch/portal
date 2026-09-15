# Implementation style

Portal lowers state-space entropy by making the valid path easy to construct and the invalid path difficult to express.

## Public shape

- `portal` is the application boundary. Consumers import from the crate root.
- Internal modules and adapter crates carry transport, board, codec, runtime, and platform detail behind that boundary.
- Public types describe Portal lifecycle, phases, profiles, capabilities, reports, and errors in the language of the rescue system.
- Backend types stay behind adapter traits and protocol-owned types.

## State shape

- Private fields represent only states created by the owning constructor or transition.
- Constructors validate external input at the boundary and return `Result` or `Option` when construction can fail.
- Enums and typestate express lifecycle phases; transitions return the next valid state.
- Providers return validated contexts; phase objects consume the previous phase to advance the conversation.
- `Option` represents an expected absence; `Result` represents an operation that can fail.
- Raw bytes enter through named codec boundaries and become owned protocol types before application code handles them.
- Reports expose observations from completed operations and cannot be assembled by consumers.

## Genericity

- Protocol profiles express interaction meaning.
- Protocol hints select compiled consumer profiles; they do not carry schemas or code.
- Board and transport adapters move protocol material.
- Fixtures supply deterministic implementations for proof.
- A concrete profile never becomes the only representation of the generic boundary by accident.

## Proof and change size

- Each staircase rung adds one primary behavior and one focused proof.
- Tests name the behavior they prove and include the loss or failure path that gives the rung its meaning.
- Customer-preserving claims follow [testing.md](testing.md); same-implementation round trips and loopback fixtures are not independent production evidence.
- A design decision belongs beside the task or specification section that consumes it.
- Formatting, compiler lints, and tests run before a rung moves to review.

## Quorum path guardrails

- Customer runtime entrypoints verify one `PortalManifest`; board addresses, confirmation streak, replica count, and read quorum come from that manifest.
- Full-packet replication is the only runtime redundancy strategy. Do not add chunk reconstruction, a direct loopback provider, or an implicit quorum default.
- Preserve `PORTAL_BOARD_POLICY_SOURCE=verified-manifest`, `PORTAL_BOARD_REPLICATION=full-packet-replication-v1`, `quorum_confirmed=`, and `BOARD_READ_QUORUM=` as visible proof indicators.

## Tooling baseline

- Rustfmt is canonical for Rust formatting.
- Workspace lints forbid unsafe code and keep Clippy warnings visible.
- Shell files retain LF endings for the musl and rescue environments.