# Portal

Portal is a protocol, and a Rust library, for point to point tunnels between
peers that never announce who they are. Two devices that hold copies of one
secret key find each other through a community of Dropspots, public stores
that anyone may write to and read, and then talk directly over HTTP/3. A
Dropspot sees the address and timing of every write and read but cannot tell
a pitch from random bytes
([Dropspot threats](spec/trust.md#dropspot-threats)).[^mint][^rescue]

## What Portal does

A rendezvous has two roles: the pitcher wants to be found, and the catcher
looks for it.

```text
pitcher                        Dropspots                        catcher
   |                               |                               |
   |-- sealed pitches, each ------>|<------ reads of every slot, --|
   |   round, to a random draw     |        as often as it can     |
   |                               |                               |
   |                opens its group's pitches, and from a quorum --|
   |                rebuilds one window's key and addresses        |
   |                                                               |
   |<---------------- knock, keyed by the window ------------------|
   |----------------- reply -------------------------------------->|
   |<============ HTTP/3 over QUIC, both keys pinned =============>|
```

1. **A community says where to meet.** A community is one public manifest:
   its Dropspots, listed by IP address, and every setting of discovery and
   tunnels. Its hash is part of every group's key, so two communities never
   read each other's pitches, even on the same Dropspots
   ([Step 1](spec/steps/01-mint-community.md)).
2. **A group is one shared key.** `portal.key` holds the community, a label,
   and 32 secret bytes. Whoever holds a copy is a member: a group has no
   identities, no member list, and no revocation
   ([Step 2](spec/steps/02-mint-portal.md),
   [Step 3](spec/steps/03-turn-portal-key.md)).
3. **The pitcher writes and never reads.** Every `round_period_ms` it draws
   Dropspots at random and writes one pitch to each. A pitch fills exactly
   one slot. Only the group can open it, only at the Dropspot it was written
   to, and to anyone else every byte of it is random
   ([Step 4](spec/steps/04-publish.md),
   [Step 5](spec/steps/05-seal-pitches.md)).
4. **A Dropspot stores and asks nothing.** Over HTTP/3, for callers it never
   identifies, it does two things: it puts a slot-sized body in a slot it
   draws at random, without saying which, and it returns all of its slots.
   Its slots start as random bytes, and it keeps no logs
   ([Step 6](spec/steps/06-write-and-store.md)).
5. **The catcher reads and never writes.** It reads Dropspots drawn at
   random, as often as it can, and tries its key on every slot. A window's
   key is shared across the grid of its rounds and Dropspots: pitches from a
   quorum of distinct Dropspots and a quorum of distinct rounds rebuild it,
   and it unseals the addresses where the pitcher accepts knocks
   ([Step 7](spec/steps/07-poll.md),
   [Step 8](spec/steps/08-open-slots.md),
   [Step 9](spec/steps/09-observe-and-hand-off.md)).
6. **A knock proves the trust.** The catcher sends one 64-byte datagram,
   keyed by the window's key, to each of those literal IP addresses. Only a
   member that rebuilt the window can make one. The pitcher answers a valid
   knock once per window, and sends nothing to anything else, a QUIC
   handshake included ([Step 10](spec/steps/10-knock.md)).
7. **The tunnel is HTTP/3 over QUIC.** The knock and its reply each carry the
   pin of a fresh key, and TLS 1.3 holds each side to the key the other
   pinned: raw public keys, with no certificate, name, or SNI
   ([Step 11](spec/steps/11-handshake.md)).
8. **A session outlives its tunnels.** The application sees one byte stream
   each way. While a tunnel carries it, neither side is at the Dropspots.
   When the path breaks, both return to them under a key only the two can
   derive, and the stream goes on with no byte lost or repeated
   ([Step 12](spec/steps/12-session.md)).

### What holds

The [trust contract](spec/trust.md) states what Portal's security rests on:

- **Dropspots are trusted for nothing.** An operator, or the network path to
  a Dropspot, sees the address and timing of every writer and reader. It
  cannot tell a pitch from random bytes, and nothing it holds ties a catcher
  to a pitcher. It can drop, replay, or withhold slots, which costs
  availability, never secrecy or authenticity; the
  [discovery formalism](spec/formalism.md) prices each.
- **Outsiders find no one.** Another group, or another community on the same
  Dropspots, opens no pitch, so it learns no address and sends no knock.
- **A pitcher is silent to strangers.** Nothing comes back from its address
  without a knock keyed by one of its live windows.
- **Every decision is local.** Once `portal.key` is opened, nothing waits on
  an authority, a name lookup, or two clocks agreeing.

### What Portal leaves out

- **No relay.** A pitcher must receive inbound UDP at an address it
  publishes, its own or a forwarded port's. Two portals that can only catch
  never meet.
- **No revocation.** A copy of `portal.key` is membership, and it opens every
  pitch the group seals under its key, past and future. Removing a member
  means minting a new group.
- **One peer.** A portal is a pipe to one member, not to its group: once a
  tunnel carries its session, its peer never changes.

## Open a portal

A portal is a pipe to one other member of its group. A member opens it with
its group's secret `portal.key`, minted from a community by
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

[`Portal`](portal/src/pipe.rs) says how a portal ends, and the
[specification](spec/index.md) says what happens inside.

## Run it on one machine

The [loopback reference community](communities/README.md) lists eight
Dropspots at `127.0.1.1` to `127.0.1.8`, which a Linux host routes to itself.
The [`open` example](portal/examples/open.rs) runs a portal as a pipe between
standard input and standard output.

```sh
cargo build --release -p portal-dropspot -p portal-cli
cargo build --release -p portal --example open

# The community's eight Dropspots, in one process.
target/release/portal-dropspot --community communities/loopback.community \
    --index 0 --index 1 --index 2 --index 3 --index 4 --index 5 --index 6 --index 7 &

# The group's key. Each member holds a copy; here both read one file.
target/release/portal-cli mint-key communities/loopback.community \
    --group-label friends --output-dir target

# Alice can be reached at 127.0.0.1:7000. Bob has no address.
echo "hello from Alice" | target/release/examples/open target/portal.key --listen 127.0.0.1:7000 &
echo "hello from Bob" | target/release/examples/open target/portal.key --catch

kill %1    # the Dropspots
```

Each portal writes out the other's line, then reports `Closed:` and the state
it ended in: the tunnels it used, the bytes it carried, and what its pitcher
and catcher counted on the way.

Members on different machines need a community whose Dropspots all of them
reach: [mint one](portal-cli/README.md#workflow), with the
[guidance](guidance/README.md) on its values, serve each of its Dropspots with
[`portal-dropspot`](portal-dropspot/README.md), and give each member a copy of
the key.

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
- [`portal-cli`](portal-cli/README.md) is the provisioning command line.
- [`communities`](communities/README.md) holds the reference communities, and
	[`ci`](ci/) the scripts that deploy them.

## Development

The Rust workspace acceptance gate:

```powershell
cargo fmt --all -- --check
cargo check --workspace --all-targets
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace --all-targets
```

The [step tests](portal-cli/tests/steps/main.rs) hold each step to its
specification, and the [rendezvous tests](portal-cli/tests/rendezvous.rs) run
whole portals against each other. The tests that
[deploy](portal-cli/tests/support/network.rs) a community serve its Dropspots
on `127.0.0.2` and up.

[^mint]: [`portal-mint`](https://github.com/goldenwitch/portal-mint) owns composition tooling and contract minting.
[^rescue]: [`portal-rescue`](https://github.com/goldenwitch/portal-rescue) owns deployment, boot, and device effects.
