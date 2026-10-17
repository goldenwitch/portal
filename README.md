# Portal

Portal is a protocol for establishing point to point tunnels through a
community of Dropspots, which see network metadata but never group or pitch
content ([Dropspot threats](spec/trust.md#dropspot-threats)).[^mint][^rescue]

## Open a portal

A portal opens from its group's secret `portal.key`, minted from a community
([Step 1](spec/steps/01-mint-community.md),
[Step 2](spec/steps/02-mint-portal.md)) by
[`portal-cli`](portal-cli/README.md#workflow). Members of a group open their
portals and find each other, and the bytes written into one come out of the
other. [`Connection`](portal/src/connection.rs) says how a pipe ends, and what
each end shows.

```rust
let portal = Portal::open("portal.key")?;
let mut pipe = portal.connect(&["192.0.2.10:7000".parse()?], vec![])?;
pipe.write_all(b"hello").await?; // tokio AsyncWrite; reading is AsyncRead
```

The [`open` example](portal/examples/open.rs) runs a portal as a pipe between
standard input and standard output.

## Repository map

- [Specification index](spec/index.md) is the entry point for the Portal
	contracts and canonical vocabulary.
- [Guidance](guidance/README.md) helps a community minter choose safe values.
- [Proposals](proposals/) hold designs under review that are not part of the
	specification.
- [`portal-core`](portal-core/Cargo.toml) holds Portal's own constructions,
	`no_std` and with no I/O, so any platform that supplies the
	[platform boundary](spec/trust.md#platform-boundary) can run them.
- [`portal`](portal/Cargo.toml) is the library that opens portals, with tokio,
	quinn, and rustls as its platform.
- [`portal-dropspot`](portal-dropspot/README.md) serves a Dropspot.
- [`portal-cli`](portal-cli/README.md) is the provisioning command line.
- [`communities`](communities/README.md) holds the reference communities, and
	[`ci`](ci/) the scripts that deploy them.

## Development

```powershell
cargo fmt --all -- --check
cargo check --workspace --all-targets
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace --all-targets
```

The tests serve Dropspots on `127.0.0.2` and up.

[^mint]: [`portal-mint`](https://github.com/goldenwitch/portal-mint) owns composition tooling and contract minting.
[^rescue]: [`portal-rescue`](https://github.com/goldenwitch/portal-rescue) owns deployment, boot, and device effects.
