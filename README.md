# Portal

Portal is a protocol for establishing point to point tunnels through a
Dropspot community that learns nothing about who is talking or what they say.
Each Dropspot is credential-free opaque storage: it sees network metadata,
never group or pitch content.[^mint][^rescue]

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

## Open a portal

Members of a group open their portals and they find each other: each portal
pitches and catches through the community's Dropspots at once, pairs with one
other open portal of the group, and the bytes written into one come out of the
other, in order and complete, whichever tunnels carry them. If a tunnel fails,
the pair finds each other again and resends what was not yet acknowledged; a
peer that is gone for good turns into an error, never a silent end.

```rust
let portal = Portal::open("portal.key")?;
let mut pipe = portal.connect(&["192.0.2.10:7000".parse()?], vec![])?;
pipe.write_all(b"hello").await?; // tokio AsyncWrite; reading is AsyncRead
```

From the command line, `open` is a pipe between standard input and standard
output:

```powershell
echo hello | cargo run -p portal-cli -- open portal.key --listen 192.0.2.10:7000
```

The [reference communities](communities/README.md) come with scripts that
deploy every Dropspot and open two members' portals and an outsider's; CI runs
them on every change.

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
- [`portal`](portal/Cargo.toml) is the core Rust library: the pitcher and
	catcher runtimes, the Dropspot caller, the knock, and the HTTP/3 tunnel, on
	tokio, quinn, and rustls.
- [`portal-dropspot`](portal-dropspot/README.md) serves a Dropspot.
- [`portal-cli`](portal-cli/README.md) owns the CLI workflows for community
	minting, `PortalKey` provisioning, validation, and running a rendezvous.
- [`communities`](communities/README.md) holds the reference communities, and
	[`ci`](ci/) the scripts that deploy them.

## Development

The Rust workspace acceptance gate runs formatting, compiler checks, Clippy,
and the full test suite, which carries rendezvous through Dropspots on
`127.0.0.2` and up:

```powershell
cargo fmt --all -- --check
cargo check --workspace --all-targets
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace --all-targets
```

CI also deploys each reference community and carries a rendezvous through it:

```sh
cargo build --release -p portal-dropspot -p portal-cli
ci/loopback.sh
ci/bridge.sh   # needs Docker; PORTAL_BRIDGE_IPV6=0 without IPv6
```

[^mint]: [`portal-mint`](https://github.com/goldenwitch/portal-mint) owns composition tooling and contract minting.
[^rescue]: [`portal-rescue`](https://github.com/goldenwitch/portal-rescue) owns deployment, boot, and device effects.
