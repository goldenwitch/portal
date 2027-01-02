# Portal

Portal is a protocol for establishing point to point tunnels through a
Dropspot community, which sees the address and timing of every write and read
but cannot tell a pitch from random bytes
([Dropspot threats](spec/trust.md#dropspot-threats)).

## Open a portal

A portal is a session with one other member of its group, and the session
carries streams. A member opens a portal with its group's secret `portal.key`,
minted from a community
([Step 1](spec/steps/01-mint-community.md),
[Step 2](spec/steps/02-mint-portal.md)) by
[`portal-cli`](portal-cli/README.md#workflow), and says where it can be
reached: its surface. Either side can then open a stream, and the other side
accepts it. Bytes written into a stream on one side come out of it on the
other.

```text
# Alice and Bob each hold a copy of the same portal.key.
# Alice can be reached at an address. Bob cannot.

# Alice                                            # Bob
key = turn("portal.key")                           key = turn("portal.key")
portal = open(key, listen(alice_addr))             portal = open(key, none())
stream = portal.open_stream()                      stream = portal.accept_stream()
stream.write("hello")                              text = stream.read()       # "hello"
reply = stream.read()    # "hi"                    stream.write("hi")
portal.close()                                     portal.close()
```

Every portal looks for its peer, and publishes where it can be reached, so two
portals meet whichever of them can be reached. Where both can, each finds the
other, and every link either makes carries the one session. A surface is
composed from these parts:

| Part | Meaning |
| --- | --- |
| `listen(address)` | Read knocks at `address`, a UDP address where the peer can reach the portal, and publish it. At an unspecified address, such as `0.0.0.0:7000`, it listens on every address of its host, and publishes the ones that lead to the community's Dropspots. |
| `advertise(address)` | Publish `address` in place of the listening one: a portal behind a forwarded port listens at one address, and its peer reaches it at another. |
| `none()` | The portal can be reached nowhere. It publishes nothing, and finds its peer only by looking. |

- `open` does not wait for the peer, and neither does `open_stream`. The
  portal's state says when the session has started, once a link with the
  peer carries it, and how it ended. A portal looks for its first peer until
  it is closed: a deadline is the application's to keep. A
  stream's `write` waits only once its community's `stream_window_bytes` are
  unacknowledged on it, or `session_window_bytes` across the session: the
  bytes leave when the peer is found.
- Each stream is its own HTTP/3 request, and so its own QUIC stream. HTTP/3
  [keeps a connection's two-way streams](https://www.rfc-editor.org/rfc/rfc9114.html#section-6.1)
  for requests, so a stream can't be one of QUIC's without it. A stream whose
  reader falls behind holds back only itself, until the writer's
  unacknowledged bytes across its streams reach `session_window_bytes`.
- `read` waits for the peer's next bytes on that stream. A stream carries
  bytes, so one `write` may arrive across several reads. `shutdown` ends this
  side's half of a stream, and `reset` ends the whole stream at once.
- A stream's `done` resolves once each side's application has read the
  other's half, or with how it was reset, or with the session's end; `close`
  lets the stream go and resolves the same way.
- `close` ends the session once its streams are done, and reports if they
  were not. A side holds at most `stream_limit` of its own streams open at
  once, until each is done, which needs its peer's half read, and opens at
  most `stream_total` in all.
- If the path between the two breaks, the portal finds its peer again. That
  shows as a pause, with no byte lost or repeated. It gives up after its
  community's `rejoin_budget_seconds`.

The same in Rust, with the [`portal`](portal/Cargo.toml) crate, on a Tokio
runtime, where a portal runs its session:

```rust
let key = portal::turn("portal.key")?;
let portal = Portal::open(key, Surface::listen(&["192.0.2.10:7000".parse()?]))?;
let state = portal.state();
state.started().await?; // once a link with the peer carries the session; or how it ended
let mut stream = portal.open_stream().await?;
stream.write_all(b"hello").await?; // tokio AsyncWrite; reading is AsyncRead
let theirs = portal.accept_stream().await; // the next stream the peer opened
```

The [`open` example](portal/examples/open.rs) runs a portal as a pipe between
standard input and standard output, a stream each way.
[`Portal`](portal/src/pipe.rs) says how a session ends, and
[`PortalStream`](portal/src/stream.rs) how a stream does. The
[specification](spec/index.md) says what happens inside.

## Test a crate built on Portal

The `testing` feature of `portal` runs members on a clock a test moves.
`Clock::manual` makes a portal clock that moves only when the test advances
its `ManualTime`, for a member made with `testing::Member::from_key_with`. A
[`testing::Network`](portal/src/testing.rs) carries Dropspot requests, knocks,
and tunnels between members of one process, in memory, so every one of
Portal's timers, QUIC's included, waits on Tokio's paused clock. The `testing`
feature of `portal-dropspot` deploys a community for a test, on that network or
on loopback: its Dropspots, its manifest, and a group's key.

```rust
#[tokio::test(start_paused = true)]
async fn a_session_on_the_paused_clock() {
    let community = Community::in_memory(settings(2)).unwrap();
    let (one, other) = (community.portal().unwrap(), community.portal().unwrap());
    let mut stream = one.open_stream().await.unwrap();
    // ...
}
```

A session over the operating system's sockets runs on real time.

## Repository map

- [Specification index](spec/index.md) is the entry point for the Portal
	contracts and canonical vocabulary.
- [Guidance](guidance/README.md) helps a community minter choose safe values.
- [What a pass visits](design/what-a-pass-visits.md) says how the library finds what a
	session's streams need next.
- [`portal-core`](portal-core/src/lib.rs) holds Portal's own constructions,
	for any platform that supplies the
	[platform boundary](spec/trust.md#platform-boundary).
- [`portal`](portal/Cargo.toml) is the core Rust library: the pitcher and
	catcher runtimes, the Dropspot caller, the knock, the HTTP/3 tunnel, and
	the session, on tokio, quinn, and rustls.
- [`portal-dropspot`](portal-dropspot/README.md) serves a Dropspot.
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
