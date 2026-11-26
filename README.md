# Portal

Portal is a protocol, and a Rust library, for point to point tunnels between
peers that are not required to announce who they are. Two devices that hold
copies of one secret key can find each other through a community of
Dropspots, public stores that anyone may write to and read, and then talk
directly over HTTP/3. A Dropspot sees the address and timing of every write
and read, but without the key it cannot tell a pitch from random bytes
([Dropspot threats](spec/trust.md#dropspot-threats)).[^mint][^rescue]

## What Portal does

A rendezvous has two roles: the pitcher wants to be found, and the catcher
looks for it. These are roles, not kinds of portal: a portal may pitch,
catch, or do both at once, writing in the one role and reading in the other,
and it takes exactly one role in any one rendezvous.

```text
pitcher                        Dropspots                        catcher
   |                               |                               |
   |-- sealed pitches, each ------>|<------ reads of every slot, --|
   |   round, to a random draw     |      each round, none awaited |
   |                               |                               |
   |                opens its group's pitches, and from a quorum --|
   |                rebuilds one window's key and addresses        |
   |                                                               |
   |<---------------- knock, keyed by the window ------------------|
   |----------------- reply -------------------------------------->|
   |<============ HTTP/3 over QUIC, both keys pinned =============>|
```

1. **A community says where to meet.** A community is one manifest, with no
   secret in it: its Dropspots, listed by IP address, and a value for every
   setting of discovery and tunnels. Its hash is part of every group's key,
   so one secret gives unrelated keys in two communities, even on the same
   Dropspots ([Step 1](spec/steps/01-mint-community.md)).
2. **A group is one shared key.** `portal.key` holds the community, a label,
   and a secret: the manifest's `group_secret_bytes` bytes of secure entropy.
   Whoever holds a copy is a member: a group has no identities, no member
   list, and no revocation
   ([Step 2](spec/steps/02-mint-portal.md),
   [Step 3](spec/steps/03-turn-portal-key.md)).
3. **Pitching writes, and must not read.** Every `round_period_ms` a pitcher
   draws Dropspots at random and writes one pitch to each. A pitch fills
   exactly one slot. It opens only under the group's key, and only as read
   from the Dropspot it was sealed for; without the key, every byte of it is
   indistinguishable from random
   ([Step 4](spec/steps/04-publish.md),
   [Step 5](spec/steps/05-seal-pitches.md)).
4. **A Dropspot has a contract, and no one's trust.** The contract is two
   operations over HTTP/3, for callers it is not required to identify: put a
   slot-sized body in a slot drawn at random, without saying which, and
   return every slot. It also asks that slots start as random bytes and that
   a Dropspot keep no logs. Anyone can run a Dropspot, and a portal checks
   none of this, so Portal's secrecy and authenticity rest on none of it
   ([Step 6](spec/steps/06-write-and-store.md)).
5. **Catching reads, and must not write.** Every `round_period_ms` a catcher
   launches reads of Dropspots drawn at random, waiting on none, and tries
   its key on every slot that comes back. A window's key is shared across
   the grid of its rounds and Dropspots: pitches that open from the
   community's quorum of distinct Dropspots and its quorum of distinct
   rounds rebuild it, and it unseals the addresses where the pitcher accepts
   knocks
   ([Step 7](spec/steps/07-poll.md),
   [Step 8](spec/steps/08-open-slots.md),
   [Step 9](spec/steps/09-observe-and-hand-off.md)).
6. **A knock proves the trust.** The catcher sends one datagram, keyed by the
   window's key, to each of those literal IP addresses, and looks up no
   name. Only the pitcher and a member that rebuilt the window hold that
   key. The pitcher answers a valid knock, at most once per window, and must
   send nothing in answer to anything else, a QUIC handshake included
   ([Step 10](spec/steps/10-knock.md)).
7. **The tunnel is HTTP/3 over QUIC.** The knock and its reply each carry the
   pin of a fresh key, and the TLS 1.3 handshake holds each side to the key
   the other pinned: raw public keys, with no certificate, name, or SNI
   ([Step 11](spec/steps/11-handshake.md)).
8. **A session outlives its tunnels.** The application sees one byte stream
   each way. While a tunnel carries the session, a side may leave the
   Dropspots, and this library does. When the path breaks, both return to
   them under a key that only the two can derive. If they meet again within
   the community's `rejoin_budget_seconds`, the stream goes on with no byte
   lost or repeated; if not, the session ends
   ([Step 12](spec/steps/12-session.md)).

### What Portal's security rests on

The [trust contract](spec/trust.md) states these as requirements, under the
assumptions of its [environment](spec/trust.md#environment): authentic
minting, a group secret and private keys that stay protected, secure local
entropy, and the cryptography the manifest selects. The tests exercise them;
this repository holds no proof of them.

- **The group's key, and nothing a Dropspot does.** A pitch's secrecy and
  authenticity rest on the key alone. A Dropspot's operator, or the network
  path to it, sees the address and timing of every writer and reader, and
  can drop, replay, or withhold slots, or show different readers different
  ones. That exposes metadata and availability, which the
  [discovery formalism](spec/formalism.md) prices.
- **A pitch opens only for its group.** A portal without the group's key
  opens none of its pitches, so it rebuilds no window's key and has nothing
  to knock with.
- **A pitcher answers only a valid knock.** In answer to any other datagram
  it must send nothing.
- **Verification is local.** Once `portal.key` is opened, each decision uses
  the key, local inputs, and evidence from the peer. None needs an
  authority, a name lookup, or the two clocks to agree.

### What Portal leaves out

- **No cover for metadata.** A Dropspot learns that an address writes there,
  reads there, or both, and when, whatever its slots hold.
- **No promise of delivery.** Dropspots can be flooded, can withhold, and can
  go away, and a pitcher can be unreachable. Then portals may not meet.
- **No relay.** A pitcher must receive inbound UDP at an address it
  publishes, its own or a forwarded port's. Two portals that can only catch
  do not meet.
- **No revocation.** A copy of `portal.key` is membership, and it opens every
  pitch the group seals under its key, past and future. Removing a member
  means minting a new group.
- **One peer.** A portal is a pipe to one member, not to its group: once a
  tunnel carries its session, its peer does not change.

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
and catcher counted on the way. Here Alice only pitches and Bob only catches;
with both `--listen` and `--catch`, a portal does both.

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

The [step tests](portal-cli/tests/steps/main.rs) check each step against its
specification, and the [rendezvous tests](portal-cli/tests/rendezvous.rs) run
whole portals against each other. The tests that
[deploy](portal-cli/tests/support/network.rs) a community serve its Dropspots
on `127.0.0.2` and up.

[^mint]: [`portal-mint`](https://github.com/goldenwitch/portal-mint) owns composition tooling and contract minting.
[^rescue]: [`portal-rescue`](https://github.com/goldenwitch/portal-rescue) owns deployment, boot, and device effects.
