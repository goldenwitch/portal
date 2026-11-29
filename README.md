# Portal

Portal is a protocol for establishing point to point tunnels through a
Dropspot community, which sees the address and timing of every write and read
but cannot tell a pitch from random bytes
([Dropspot threats](spec/trust.md#dropspot-threats)).

## Open a portal

A portal is a pipe to one other member of its group. A member opens it with
its group's secret `portal.key`, minted from a community
([Step 1](spec/steps/01-mint-community.md),
[Step 2](spec/steps/02-mint-portal.md)) by
[`portal-cli`](portal-cli/README.md#workflow), and says how it finds its peer.
The bytes written into one portal come out of the other.

```text
# Alice and Bob each hold a copy of the same portal.key.
# Alice can be reached at an address. Bob cannot.

# Alice                                          # Bob
portal = open("portal.key", pitch(alice_addr))   portal = open("portal.key", catch())
portal.write("hello")                            text = portal.read()       # "hello"
reply = portal.read()    # "hi"                  portal.write("hi")
portal.close()                                   portal.close()
```

`open` composes how the portal finds its peer from these parts:

| Part | Meaning |
| --- | --- |
| `pitch(address)` | Be found at `address`, a UDP address where the peer can reach the portal, which listens there and publishes it. A portal behind a forwarded port gives two: the address it listens at, and the one its peer reaches. |
| `catch()` | Look for the peer. It needs no address. |

Two portals meet when one pitches and the other catches. A portal that does
both meets its peer whichever of the two can be reached.

- `open` does not wait for the peer, and `write` waits only once about a
  megabyte is unacknowledged: the bytes leave when the peer is found.
- `read` waits for the peer's next bytes. A portal carries a stream, so one
  `write` may arrive across several reads.
- `close` ends the portal once what was written has arrived, and reports if
  it did not.
- If the path between the two breaks, the portal finds its peer again. That
  shows as a pause, with no byte lost or repeated. It gives up after its
  community's `rejoin_budget_seconds`.

The same in Rust, with the [`portal`](portal/Cargo.toml) crate:

```rust
let find = Find::pitch(&["192.0.2.10:7000".parse()?]).and(Find::catch());
let mut portal = Portal::open("portal.key", find)?;
portal.write_all(b"hello").await?; // tokio AsyncWrite; reading is AsyncRead
```

The [`open` example](portal/examples/open.rs) runs a portal as a pipe between
standard input and standard output, and
[`Portal`](portal/src/pipe.rs) says how a portal ends. The
[specification](spec/index.md) says what happens inside.

## Repository map

- [Specification index](spec/index.md) is the entry point for the Portal
	contracts and canonical vocabulary.
- [Guidance](guidance/README.md) helps a community minter choose safe values.
- [`portal-core`](portal-core/src/lib.rs) holds Portal's own constructions,
	for any platform that supplies the
	[platform boundary](spec/trust.md#platform-boundary).
- [`portal`](portal/Cargo.toml) is the core Rust library: the pitcher and
	catcher runtimes, the Dropspot caller, the knock, the HTTP/3 tunnel, and
	the session, on tokio, quinn, and rustls.
- [`portal-dropspot`](portal-dropspot/README.md) serves a Dropspot.
- [`portal-contracts`](portal-contracts/README.md) is an optional layer of typed
	messages, agreed through [extensions](spec/extensions.md), as
	[proposals/contracts.md](proposals/contracts.md) describes.
- [Proposals](proposals/) hold optional designs over the specification.
- [`portal-cli`](portal-cli/README.md) is the provisioning command line.
- [`communities`](communities/README.md) holds the reference communities, and
	[`ci`](ci/) the scripts that deploy them.

## Development

The Rust workspace acceptance gate:

```powershell
bash ci/spdx.sh
cargo fmt --all -- --check
cargo check --workspace --all-targets
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace --all-targets
```

The tests that [deploy](portal-cli/tests/support/network.rs) a community
serve its Dropspots on `127.0.0.2` and up.

## Licensing

**Dual-license (BUSL-1.1 + Commercial):**

- **Community**: Business Source License 1.1 (BUSL-1.1) with an Additional Use
	Grant permitting Production Use if you and your affiliates made **less than
	100 million US dollars** in combined gross revenue in the prior fiscal year.
	See [`LICENSE`](LICENSE).
- **Commercial/Enterprise**: available under a separate agreement. See
	[`COMMERCIAL-TERMS.md`](COMMERCIAL-TERMS.md).

*Change Date/License*: [`LICENSE`](LICENSE) specifies a Change License of
**MIT** on **2030-11-28**.

Every source file opens with `SPDX-License-Identifier: BUSL-1.1`, which
[`ci/spdx.sh`](ci/spdx.sh) checks; `ci/spdx.sh --fix` adds it to new files.
