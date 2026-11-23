# Portal trust contract

This contract states the security requirements that hold across every
[step](index.md#steps). Each step file carries its own concrete checks.

## Runtime trust independence

`PortalKey` minting gives every group member the same secret `PortalKey`
containing the verified community, `group_label`, and `group_secret`.
The verified community hash, label, and secret derive the `group_key` that
authenticates discovery, establishes direct tunnels, and authorizes tunnel use.
After opening `portal.key`, every verification decision uses the `PortalKey`, local
environmental inputs, and evidence received from the peer. Verification keeps
working while minting authorities, online revocation services, and external
time services are unreachable.

## Community separation

Communities MUST be cryptographically separate: the community hash MUST enter
every discovery and tunnel context, so no `Portal` can decrypt another
community's pitches.

## Discovery

The Dropspot is hostile storage and delivery. Whoever runs it can inspect slot
contents and traffic metadata, and can drop, replace, replay, reorder, or
withhold slot contents, or present different contents to different readers.
Discovery acceptance relies on cryptographic verification under the group
key. Dropspot availability remains a delivery assumption.

- Within a rendezvous, a pitcher writes to Dropspots and accepts no input from
  them, so a hostile Dropspot has no channel into its pitching. A catcher reads
  Dropspots and writes nothing to them, so no Dropspot holds anything that ties
  a catcher to a pitcher. A portal may pitch in one rendezvous and catch in
  another, never both in the same rendezvous.
- A pitch is sealed under a key derived from the group key and its
  Dropspot index, so only a member of the group can open it. Its encrypted
  payload carries the publication id, round, witnessed time, and a share of
  each window that covers its round, as defined in
  [step 5](steps/05-seal-pitches.md).
- A window's key is rebuildable only from its width shares at
  `quorum_dropspot_count` distinct Dropspot indices and its length shares at
  `round_quorum_count` distinct rounds of that window; shares of different
  windows never combine.
- Every pitch is bound to the Dropspot index it is written to and opens only
  when read from that index.
- Every byte of a pitch is indistinguishable from random to anyone without the
  keys, so a Dropspot cannot tell which slots hold pitches.
- An accepted handoff has passed integrity, group-membership, and replay
  checks.

## Dropspot threats

Dropspots are the commons, which gives them two properties:

- **Open writing.** Anyone can write to any Dropspot without identifying
  themselves, and every write replaces a uniformly random slot. A Dropspot's
  write load is the sum of every community's pitchers and everyone else who
  writes to it.
- **Open hosting.** Anyone can run a Dropspot, and a community lists Dropspots
  run by others. One operator may run many Dropspots, each under its own host.

Pitch secrecy and authenticity rest on the preshared trust under both
properties. What they expose is availability and metadata, priced by the
[discovery formalism](formalism.md).

### Flooding

Open writing makes every write count alike: a flooder's write, another
community's pitch, and a community's own pitch each displace one random slot
([survival](formalism.md#survival)). A flooder spreads writes across every
Dropspot or denies whole Dropspots, whichever is cheaper
([flooding](formalism.md#flooding)), and denial lasts only as long as the
flood ([denial window](formalism.md#denial-window)).

### Capture and Sybil

Open hosting lets an operator control every index it runs. It sees the
network address and timing of every writer and reader there, and it can drop,
replay, or withhold slot contents, or show different readers different
contents. The network path to a Dropspot sees the same metadata its operator
does. A Sybil operator runs many indices under separate hosts. The
[capture](formalism.md#capture) and [withholding](formalism.md#withholding)
forms price how many indices an operator needs, and every index counts once
whoever runs it. Open writing lets anyone replay without holding an index, by
writing back the slots it read; the capture form prices that too. A replayed
window is no longer live, so replay costs a catcher a spent knock and never
yields a tunnel.

## Direct contact and tunnels

- Direct contact begins with a knock keyed by a window's key, which only a
  member that rebuilt the window from its pitches holds, so a valid knock
  proves both the preshared trust and that the catcher observed the window. A
  knock that reaches the wrong location reveals only the catcher's own address
  and one opaque packet. A pitcher silently reads every knock and replies only
  to a valid one, at most once per window, and a catcher dials only literal
  addresses taken from a window.
- The knock and its reply carry the pins of fresh tunnel keys, vouched for by
  the window's key. The tunnel is standard HTTP/3 over QUIC with TLS 1.3, in
  which each side proves live possession of its pinned key, so the trust the
  knock proved holds the connection and nothing is added to TLS.
- The two portals' clocks are never compared: every time limit is one side's
  local duration, and the tunnel is generic, so any time agreement belongs to
  a protocol built on top of it.
- A session outlives its tunnels. Each end signs every tunnel's two pins with
  its session key, and a tunnel carries the session only once the signature
  of the session's peer has verified on it. Only the two portals that started
  a session can continue it, though any member can start one: a group has no
  member identities. While a tunnel carries a session, its ends are free to
  leave the Dropspots, so a session need show them nothing but its search for
  its peer.

## Verification transitions

| Transition | Step | Required evidence | Result |
| --- | --- | --- | --- |
| Mint PortalKey | [2](steps/02-mint-portal.md) | Verified community files, a `group_label`, and fresh group entropy | Secret `portal.key` containing a `PortalKey` |
| Turn portal key | [3](steps/03-turn-portal-key.md) | Validated secret `portal.key` | `PortalKey` ready for discovery |
| Accept discovery | [8](steps/08-open-slots.md), [9](steps/09-observe-and-hand-off.md) | Integrity, group-membership, binding, and quorum checks | A window's key and addresses from a member of the group |
| Accept knock | [10](steps/10-knock.md) | Knock authentication under a live window's key that has answered no knock | Reply carrying the pitcher's pin; source admitted with both pins |
| Authenticate tunnel | [11](steps/11-handshake.md) | An admitted source, and live possession of both pinned keys in a full TLS 1.3 handshake | Authenticated connection of the window |
| Join session | [12](steps/12-session.md) | A `Hello` under the session key of the session's peer, signing the tunnel's two pins | Tunnel that carries the session |

Failed checks leave the next state unavailable and produce an explicit local
failure.

## Error and state contract

Local failure categories are `InvalidPortalKey`, `ClockUnavailable`,
`InvalidMessage`, `InvalidState`, `DiscoveryAuthenticationFailed`,
`PeerNotAuthorized`, `PublicationInactive`, `KnockRejected`,
`CapacityExceeded`, and `DeadlineExceeded`. They describe semantics, not frozen
Rust names. A pitcher reports a rejected knock only locally. Errors and
telemetry redact secrets, opened pitches, window keys, and knock MACs.

```text
PortalKeyTurned -> DiscoveryAuthenticated -> KnockAnswered
            -> PeerTlsAuthenticated -> ApplicationReady -> Closed
```

The pitcher uses its registered publication in place of received discovery,
and a valid knock in place of a received reply. Each peer records only
transitions justified by evidence it verified; the two views progress
asynchronously. Discovery handoffs, verified TLS peers, ready tunnels, and
joined tunnels are distinct types or private construction boundaries. Pending states time out
under the handshake budget. Admission control comes before expensive issuance
or decryption where possible, and no transition depends on logging.

## Platform boundary

The Portal protocol requires execution and timers, QUIC, networking, secure
entropy, and a clock. A hosted implementation obtains these capabilities from
its runtime and operating system; a bare-metal implementation supplies them
from its platform. Each implementation owns its adapters and platform
integration.

## Environment

Verification assumes authentic minting, a protected group secret and private
keys, secure local entropy, the selected cryptographic guarantees, and the
specified behavior of the local clock and storage. Compromise of any copy of
a member is modeled explicitly: it exposes every pitch the group has sealed or
will seal, including pitches recorded before the compromise, and admits the
holder as a member until every remaining member replaces its `PortalKey` with
one from a newly minted group and opens a replacement `Portal`. Availability additionally requires
delivery and direct connectivity: a Dropspot can prevent delivery, and a peer
can refuse a handshake. Security must hold under those conditions; progress
claims state their delivery and scheduling assumptions separately.

## Proof obligations

| ID | Obligation |
| --- | --- |
| T1 Local verification | The `PortalKey`, local environmental inputs, and Dropspot/direct-peer evidence determine verification outcomes independently of authority-service availability. |
| T2 Trust confinement | Every accepted peer proves membership in the portal's group; received evidence satisfies that proof. |
| T3 Discovery authenticity | Every accepted handoff satisfies the integrity, group-membership, and replay checks. |
| T4 Tunnel binding | Every authenticated tunnel proves live possession of the two keys whose pins its knock and reply carried under the window's key. |
| T5 Credential freshness | Distinct new-tunnel issuances use independently generated keys; key access and retirement follow the lifecycle rules. |
| T6 Material placement | The group secret and private keys remain local; pitches carry only the specified contents and sealing. |
| T7 Adversarial safety | Each reachable state under adversarial discovery or handshake input preserves T2-T6, T8, and T9; rejection and loss of availability remain possible. |
| T8 Dropspot binding | Every counted pitch was opened under the index of the Dropspot it was read from; a pitch copied to another Dropspot never opens there. |
| T9 Pitcher silence | A pitcher replies only to direct contact that proves the preshared trust, and every byte of a knock is indistinguishable from random to anyone without the keys. |
| T10 Window authorization | Every ready tunnel was admitted by a knock under the key of a window the pitcher emitted, and is held by the key that knock pinned. |
| T11 Session continuity | Every tunnel that carries a session verified, under the session key of the session's peer, a signature of that tunnel's two pins. |

Each proof states its algorithms, encodings, compromise assumptions, clock and
storage model, and imported TLS/QUIC guarantees. Authentication correspondence
is conditional on the specified keys staying uncompromised; discovery
confidentiality assumes the group secret is never exposed. A formal proof
identifies its proof system and target specification or implementation, maps
transitions to preconditions and postconditions, and records which
obligations it proves and which it assumes. Tests and proofs are separate
artifacts.

## Acceptance matrix

| Case | Required result | Step | Obligation |
| --- | --- | --- | --- |
| Authority services denied; Dropspot and peer reachable | Discovery, a tunnel, and a request succeed with zero authority-service requests | all | T1 |
| Tampered publication id, round, witnessed time, share, or sealed addresses; a pitch from another group | No opened pitch, or no observed window | 8, 9 | T3, T6 |
| Pitch copied from one Dropspot to another | Fails to open at the second | 8 | T3, T8 |
| Sealed pitches compared with random slots | Indistinguishable | 5 | T6 |
| Pitch malformed after opening | Adds nothing | 8 | T6, T7 |
| A window's shares from `quorum_dropspot_count` distinct Dropspots and `round_quorum_count` distinct rounds | Observed window; a second pitch from one Dropspot or one round adds nothing | 9 | T3 |
| Lingering pitches of earlier rounds | Count only toward the windows that cover their rounds | 9 | T3 |
| Pitcher restart, which begins a new publication | Discovered again on the new publication's axis | 4, 9 | T3 |
| Knock with failed authentication, for a window no longer live, or for a window that already answered | Pitcher sends nothing | 10 | T9 |
| Knock delivered to a location other than the pitcher | Recipient holds only the catcher's address and one opaque packet | 10 | T9 |
| Pitch replayed after its publication retires or its pitcher restarts | No ready tunnel | 10, 11 | T3, T4 |
| Copy of a valid knock that arrives first, from another source | Its source fails the handshake without the pinned key; the window is spent | 10, 11 | T4, T10 |
| Missing client key, a certificate, or a key whose pin differs | Handshake fails | 11 | T2, T4 |
| Two connections, sequential or concurrent | Distinct tunnel keys, each from its own knock | 10, 11 | T5 |
| QUIC from a source no knock admitted, or a second handshake on one admission | Pitcher sends no QUIC packet | 11 | T9 |
| Publication or `Portal` retirement races the handshake | Retirement first fails the handshake; a completed handshake keeps its tunnel | 11 | T2, T3, T7 |
| A `Hello` made for another tunnel, the peer's key over another key's signature, or a side's own `Hello` returned to it | The tunnel carries nothing of the session | 12 | T11 |
| A `Hello` of a session key other than the peer's | The tunnel carries nothing of the session | 12 | T11 |
| Untrusted clock, portal replacement, entropy failure, or resource cap | Explicit failure or close | all | T5, T7 |
