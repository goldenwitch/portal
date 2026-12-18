# Proposal: one way to open a session, and a session you can wait on

Status: **proposed, and implemented with it** (goldenwitch/portal#37).
Nothing in `spec/` changes: Step 12 already lets a portal publish and poll at
once, and already merges the links that two rendezvous between the same pair
make into one session.

## Need

An application's call pattern tells its author what each call promises: its
name, whether it is `async`, and what it returns. Where the promise is not
what the call does, the author builds on the promise. Portal's session API
makes three such promises it does not keep.

- **`connect` promises a peer.** `Member::connect` reads as a socket's
  `connect`, which returns once there is a peer. It returns at once, with the
  session still `Unpaired`: a portal opens before its peer comes, so that
  streams can be written while it is found. Portal Rescue's machine read it as
  its name says, and tells the operator that the desk is there before any desk
  is found (goldenwitch/portal-rescue#12).
- **There are two ways to open one session.** `Portal::open(path, find)` is
  `Member::turn(path)?.connect(find)`, under another verb. An author learns
  both, and the less honest verb is the one every caller outside the README
  uses.
- **"The session has started" has no name.** Step 12 says a session has
  started once a tunnel carries it. The only way to wait for that is
  `state().wait_for(PortalStatus::Linked)`, which needs the author to know
  that the status enum holds the session's progress, and that `Linked`, a
  status that later gives way to `Rejoining`, is how to spell *started*, which
  happens once. Portal's own tests write it so; no application has.

A fourth asks a question the application rarely has an answer to:

- **Roles are an application's choice.** `Find` asks each portal to pitch,
  catch, or both. A portal that both pitches and catches meets its peer
  whichever of the two can be reached, and Step 12 merges whatever links form
  into one session. Few applications have a reason to give up one half: the
  roles of a rendezvous are a matter for the steps, not for the caller.

## Decisions taken (from review)

1. **One path to open a session.** `Portal::open(key, surface)` takes a turned
   `PortalKey`, which the portal owns for its life, as the vocabulary says.
   `Member::connect` and the path-taking `Portal::open` go.
2. **Turning is Step 3, named so.** `portal::turn(path)` reads and turns a
   `portal.key`, failing only with `InvalidPortalKey`. `PortalKey::from_file`
   stays for a key already in memory. `turn` is a function, not a method of
   `PortalKey`, which lives in `portal-core` and reads no files.
3. **`Member` is internal.** Applications open portals; they do not hold
   members. A test that needs a clock it moves, or the network in memory, builds
   a member through `portal::testing`, as it does today.
4. **Every portal pitches and catches.** `Find` and its roles go. A portal
   always polls, and publishes wherever it can be reached. The roles stay what
   the steps make them: the two parts of one rendezvous, in which the portal
   that writes never reads and the one that reads never writes.
5. **Where a portal can be reached is its `Surface`.** A `Surface` is the
   addresses a portal accepts knocks at, which it publishes (Step 10). It is
   composed from parts:
   - `Surface::listen(addresses)`: bind there, and publish what was bound. An
     unspecified address, such as `0.0.0.0`, listens on every address of the
     host and publishes the ones the host sends from toward the community's
     Dropspots of that family, since its peers reach those Dropspots too; with
     no route to one, `open` fails with `InvalidState`.
   - `.advertise(addresses)`: publish these instead, such as a forwarded
     port's public address.
   - `Surface::none()`: the portal can be reached nowhere, so it publishes
     nothing and finds its peer only by polling. This is a fact about the
     network, not a role.

   Later parts, such as a surface of every interface's address, compose the
   same way without changing `open`.
6. **The session's two events have names, on its state.** `Observed<PortalState>`
   gains `started()` and `ended()`:
   - `started()` resolves once the session has started, at once if it already
     has, or to `NotStarted`, an `Error` that carries the `End` it reached
     without starting: a session closed before any peer came ends `Delivered`,
     which is no start.
   - `ended()` resolves to how it ended.

   They take `&self`, so a handle shared between tasks waits on either. They
   live on the state handle, not on `Portal`: an application often hands its
   portal on, as Portal Contracts' `Contracted::start` takes it, and the handle
   is a clone it keeps. Everything else, rejoining, telemetry, failures, stays
   where it is: `now`, `until`, `wait_for`, `wait_for_failure`, and the
   journal.
7. **`local_addresses()` becomes `listening_at()`**: the addresses the portal
   reads knocks at, with the ports it was given. It is not a `Surface`, which
   may advertise other addresses.
8. **A first peer is waited for without limit.** A portal looks for its first
   peer until it is closed, as before; how long to wait is the application's
   concern, which it keeps by closing or aborting the portal. If that proves a
   chore, sugar for it comes later.
9. **A portal needs a Tokio runtime,** where it runs its session. `open`
   outside one fails with `InvalidState` rather than panicking.
10. **The crate's root is an application's API.** It holds what opening and
    using a session needs: `turn`, `Portal`, `Surface`, `PortalKey` and the
    manifest, the session's state, telemetry and events, and streams; and the
    two things serving a Dropspot needs, `dropspot_server` and `OsEntropy`.
    The steps' parts, the pitcher and catcher with their publications and
    tunnels, the Dropspot caller, the tunnel key, `Clock`, and the crates their
    types come from (`quinn`, `h3`, `h3_quinn`, `http`, `bytes`), are shown only
    through `testing`, for tests of the steps.

## Rust API sketch

```rust
let key = portal::turn("portal.key")?;               // Step 3
let portal = Portal::open(key, Surface::listen(&[address]))?;
let state = portal.state();                          // keep it; the portal can move on

state.started().await?;                              // Step 12: started, or NotStarted
let stream = portal.open_stream().await?;
// ...
let end = state.ended().await;                       // Delivered, Abandoned, Broken
```

A portal that cannot be reached:

```rust
let portal = Portal::open(key, Surface::none())?;
```

A test on the network in memory:

```rust
let portal = network.member(key).open(Surface::listen(&[address]))?;
```

## What does not change

- The steps, the trust contract, and every wire format. Portal already merges
  links from both directions (Step 12; `two_portals_carry_bytes_both_ways`),
  and already never knocks its own publications.
- Streams, `close`, `abort`, and `state()`.

## Implementation outline

- `portal/src/pipe.rs`: `Find` becomes `Surface`; `connect` becomes
  `Member::open`, which always catches and pitches where the surface has
  addresses; `Portal::open(key, surface)`; `listening_at()`; `started()` and
  `ended()` on `Observed<PortalState>`.
- `portal/src/lib.rs`: `turn`; the root holds the application's API, and
  `testing` the steps' parts, `Member` among them.
- `portal-cli`, `portal-dropspot`'s testing helpers, the example, the tests,
  and the README follow. Tests of a portal that only pitches go: no portal
  does. Tests of a portal that only catches use `Surface::none()`.
- `AGENTS.md` drops the invariants that a pitcher never reads and a catcher
  never writes, which spoke of portals; the steps keep them for each part of a
  rendezvous.

Downstream, Portal Contracts and Portal Rescue follow when they next take
Portal: goldenwitch/portal-contracts#21 builds `Contracted::start` on
`started()`, and goldenwitch/portal-rescue#12 on that.
