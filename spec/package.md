# Portal composition

This document owns the first user-facing composition contract for Portal. The composition is a small descriptor that can be carried into any minimal execution entry point; it is not a bundle of runtime binaries to hand out.

## Composition

A composition contains the shared facts that every Portal entry point must use:

```text
portal-composition/
  composition.json
  composition.sha256
```

The descriptor names one composition, the protocol profile, the known board profile, and one or more execution entry points. A desktop process, a rescue initramfs, a test harness, or a future minimal launcher can all consume the same descriptor.

## Descriptor

`composition.json` uses the `portal-composition-v1` format. Its authoritative fields are:

- `composition_id`: the user-facing identity of the composed Portal;
- `portal_entropy_hex`: the unique 256-bit root entropy minted for this Portal;
- `protocol`: compiled protocol identifier, version, and encoding;
- `board`: the known board profile and frozen list of 16 server identities, addresses, and server names;
- `channel`: the frozen channel identity, authenticated domain, key, and required continuous-round count;
- `entrypoints`: named execution contexts, each with a kind and target.

The descriptor is canonical pretty-printed JSON with a final newline. `composition.sha256` records the SHA-256 digest of those exact bytes. A runtime entry point verifies the descriptor before selecting its named execution context.

Hashes provide integrity and reproducibility checks. They do not establish publisher authenticity; a signed composition or signed composition index is a later trust layer.

## Commands

Mint once, then select the same composition from any minimal entry point:

```powershell
cargo run -p portal-compose -- mint `
    --output .\target\portal-composition `
    --composition-id field-kit `
    --board-server board-00 127.0.0.1:4646 localhost `
    --board-server board-01 127.0.0.1:4646 localhost `
    --channel-id portal-target `
    --channel-domain portal.wake.v1 `
    --required-rounds 3 `
    --entrypoint desktop desktop x86_64-pc-windows-msvc `
    --entrypoint rescue uefi-initramfs x86_64-unknown-linux-musl
cargo run -p portal-compose -- verify --composition .\target\portal-composition
cargo run -p portal-compose -- select --composition .\target\portal-composition --entrypoint desktop
cargo run -p portal-compose -- select --composition .\target\portal-composition --entrypoint rescue
```

Repeat `--board-server ID ADDRESS SERVER_NAME` until all 16 well-known USB servers are present.

For a Cloudflare Worker deployment, use the Worker hostname with port `443` as `ADDRESS` and the same hostname as `SERVER_NAME` for each of the 16 entries. The board client uses public WebPKI roots when no local pinned board certificate is supplied. The Worker path remains `/board/v1/endpoint/{index}/{post|read}`.

The mint command writes only the descriptor and its detached hash. It does not copy or distribute the desktop executable, rescue image, kernel, or initramfs. Those are runtime entry-point concerns and can be supplied by the local environment. The channel key is derived from the frozen Portal entropy, channel identity, and domain; the entropy is the root secret both Portal instances must carry.

## Execution boundary

The composition describes behavior shared by all entry points: protocol hint, board profile, and composition identity. Runtime adapters remain responsible for execution: a desktop adapter selects `desktop`, while UEFI and initramfs select `rescue`. The descriptor is a verified composition contract, not a general-purpose command interpreter.