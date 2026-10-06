# Portal

Portal is a protocol for establishing point to point tunnels through a
Dropspot community that learns nothing about who is talking or what they say.
Each Dropspot is credential-free opaque storage: it sees network metadata,
never group or bootstrap content.[^mint][^rescue]

The Portal protocol and verification contracts are independent of a particular
runtime. A platform implementation supplies execution and timers, QUIC,
networking, secure entropy, and a clock through its adapters. The
[platform boundary](spec/trust.md#platform-boundary) describes this contract.

## Provision a Portal

Use `portal-cli` for both provisioning steps: first create and mint the
community, then mint and validate its group's `PortalKey`. A community is an
agreed set of parameters. Create a manifest source from the example community,
edit it, and mint it into the community's `.community` and `.hash` files:

```powershell
cargo run -p portal-cli -- init manifest.toml
cargo run -p portal-cli -- validate manifest.toml
cargo run -p portal-cli -- mint manifest.toml
```

The [manifest](spec/manifest.md) is one canonical byte string, and its SHA-256
community hash identifies the community. `portal-cli` verifies the hash when
minting a `PortalKey`; discovery and tunnel contexts bind it, so any change,
including only the name or version, makes a new community.

### Mint a PortalKey

After minting the community files, mint a group credential and validate it:

```powershell
cargo run -p portal-cli -- mint-key manifest.community --group-label team-a
cargo run -p portal-cli -- validate portal.key
```

`portal.key` contains the group's secret and grants membership. Share it only
with intended members; do not publish it. The repository ignores `portal.key`
so it is not accidentally committed.

## Repository map

- [Specification index](spec/index.md) is the entry point for the Portal
	contracts and canonical vocabulary.
- [Guidance](guidance/README.md) helps a community minter choose safe values.
- [Proposals](proposals/) hold designs under review that are not part of the
	specification, such as
	[dual key regression for group keys](proposals/dual-key-regression.md).
- [`portal-core`](portal-core/Cargo.toml) holds Portal's own constructions as
	`no_std` functions with no I/O, starting with the community manifest parser
	and community hash.
- [`portal`](portal/Cargo.toml) is the core Rust library.
- [`portal-cli`](portal-cli/README.md) owns the CLI workflows for community
	minting, `PortalKey` provisioning, and validation.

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
