# Portal contract manifest

A minted Portal carries a canonical contract manifest. The manifest describes
the behavior that compatible Portal roles can execute together.

## Current shape

The Rust representation is `portal_compose::ContractManifest` and contains:

- `identifier` and `version`;
- roles and their declared capabilities;
- named states;
- transitions with source state, target state, role, request, and optional effect.

The manifest is canonical pretty-printed JSON with a final newline. Its SHA-256
digest is the contract commitment. Minted Portal channel derivation includes
that digest, so portals carrying different contracts derive different wake
keys even when their entropy, channel id, and channel domain match.

Validation checks that roles, states, transitions, and capabilities are named,
unique, and internally connected. A transition effect must be declared by its
owning role.

## Minimal authoring example

The built-in `portal.remote-shell` manifest provides the first authoring shape:

```text
roles: controller, executor
capability: executor -> process.exec
states: ready -> running -> closed
transitions:
  shell.open: ready -> running
  shell.execute: running -> running, effect process.exec
  shell.close: running -> closed
```

This manifest establishes the contract identity and declared effect surface.
The generic execution runtime and host capability adapter are the next contract
layer; this manifest is the canonical input they will consume.

## Minting

`portal-compose` currently emits the contract-bearing composition with the
remote-shell manifest as its minimal default. The composition hash covers the
contract manifest, board profile, quorum policy, channel identity, and entry
points. Later authoring work will expose user-authored manifests directly in
the mint command.
