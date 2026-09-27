# Portal

Portal is a protocol for establishing point to point tunnels through a
Dropspot community that learns nothing about who is talking or what they say.
Each Dropspot is credential-free opaque storage: it sees network metadata,
never identities, channels, or bootstrap content.[^mint][^rescue]

The Portal protocol and verification contracts are independent of a particular
runtime. A platform implementation supplies execution and timers, QUIC,
networking, secure entropy, and a clock through its adapters. The
[platform boundary](spec/trust.md#platform-boundary) describes this contract.

## Mint a community

A community is an agreed set of parameters. Create the single TOML community
document, fill in the unresolved settings, and validate or mint it:

```powershell
cargo run -p portal-community-cli -- init community.toml
cargo run -p portal-community-cli -- validate community.toml
cargo run -p portal-community-cli -- mint community.toml
```

The initializer labels reference values and leaves unresolved decisions blank.
`mint` validates the complete document, records the derived quorum count, and
records a frozen community hash. Portal minting verifies that hash using the
same canonical identity function and binds it into discovery and tunnel
contexts. A changed setting requires a new community version and identity.

## Repository map

- [Specification index](spec/index.md) is the entry point for the Portal
	contracts and canonical vocabulary.
- [`portal-core`](portal-core/Cargo.toml) holds Portal's own constructions as
	`no_std` functions with no I/O, starting with the canonical community
	manifest hash.
- [`portal`](portal/Cargo.toml) is the core Rust library; it validates
	community manifests and exposes their verified settings.
- [`portal-community-cli`](portal-community-cli/README.md) defines, validates,
	and mints community manifests.

## Development

The Rust workspace acceptance gate runs formatting, compiler checks, Clippy,
and the full test suite:

```powershell
cargo fmt --all -- --check
cargo check --workspace --all-targets
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace --all-targets
```

[^mint]: [`portal-mint`](https://github.com/goldenwitch/portal-mint) owns composition tooling and contract minting.
[^rescue]: [`portal-rescue`](https://github.com/goldenwitch/portal-rescue) owns deployment, boot, and device effects.
