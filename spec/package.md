# Portal minting and composition

This document owns the composition data contract for Portal. The composition is
a small descriptor that can be carried into any minimal execution entry point;
the private `portal-mint` repository owns the CLI that creates and verifies it.

## Portal manifest and board manifest

A `PortalManifest` is the verified composition descriptor that every Portal entry point must use. It contains the shared facts for identity, protocol, board policy, channel, and entry points. Its nested `BoardManifest` carries the frozen board locations and an exact copy of the same confirmation/redundancy policy:

```text
portal-composition/
  composition.json
  composition.sha256
```

The descriptor names one composition, the protocol profile, the known board profile, and one or more execution entry points. An operator process, a rescue initramfs, or a minimal launcher can consume the same descriptor.

## Descriptor

`composition.json` uses the `portal-composition-v1` format. Its authoritative fields are:

- `composition_id`: the user-facing identity of the composed Portal;
- `contract`: the canonical contract manifest and its role/effect model;
- `portal_entropy_hex`: the unique 256-bit root entropy minted for this Portal;
- `protocol`: compiled protocol identifier, version, and encoding;
- `policy`: the confirmation count and redundancy policy for the Portal wake;
- `board`: the known board profile, frozen list of 16 endpoint identities/addresses/names, 16 slots per endpoint, and a mirrored copy of `policy`;
- `channel`: the frozen channel identity and authenticated domain; confirmation policy is owned by `policy`;
- `entrypoints`: named execution contexts, each with a kind and target.

The descriptor is canonical pretty-printed JSON with a final newline. `composition.sha256` records the SHA-256 digest of those exact bytes. The contract manifest has its own canonical SHA-256 commitment, and the channel key derivation includes that commitment. A runtime entry point verifies the descriptor before selecting its named execution context.

Hashes provide integrity and reproducibility checks. They do not establish publisher authenticity; a signed composition or signed composition index is a later trust layer.

## Tool boundary

`portal-mint` owns the `mint`, `verify`, and `select` commands. Its README
contains the invocation recipe. The tool writes the descriptor and detached
hash; this specification defines what those files mean and what a runtime must
verify before selecting an entry point.

The current minimal mint emits the `portal.remote-shell` contract manifest.
Runtime entry points receive their executable, image, kernel, and initramfs
artifacts from their local environment. The channel key is derived from the
frozen Portal entropy, contract digest, channel identity, and domain; the
entropy is the root secret both Portal instances must carry.

## Execution boundary

The composition describes behavior shared by all entry points: protocol hint, board profile, and composition identity. Runtime adapters remain responsible for execution: an operator runtime selects `operator`, while UEFI and initramfs select `rescue`. The descriptor is a verified composition contract; runtime adapters execute the selected entry point.