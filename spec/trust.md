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
  payload carries the `bootstrap`, round, witnessed time, and index-specific
  `knock_material` share as defined in [step 5](steps/05-seal-pitches.md).
- Each pitch carries one index-specific share of its round's `knock_material`.
  A round's `knock_material` is reconstructable only from a quorum of distinct
  index shares; shares
  from different rounds never combine toward one round's quorum.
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
contents. A Sybil operator runs many indices under separate hosts. The
[capture](formalism.md#capture) and [withholding](formalism.md#withholding)
forms price how many indices an operator needs, and every index counts once
whoever runs it.

## Direct contact and tunnels

- Direct contact begins with a knock keyed by a window's key, which only a
  member that rebuilt the window from its pitches holds, so a valid knock
  proves both the preshared trust and that the catcher observed the window. A
  knock that reaches the wrong location reveals only the catcher's own address
  and one opaque packet. A pitcher silently reads every knock and replies only
  to a valid one, at most once per window, and a catcher dials only literal
  addresses taken from a window.
- Before a session becomes ready, the pitcher verifies a connection-bound
  block containing exactly `required_contiguous_rounds` contiguous round
  records. Each record holds its round's `knock_material`, which only a catcher
  that opened a quorum of that round's pitches can know.
- Each tunnel uses freshly issued, role-specific credentials, and mutual TLS
  proves live possession of each leaf key.
- Connection-bound proofs tie both directions to the run's round key, the
  bootstrap, and the roles. Both peers establish authorization before
  exposing application operations.

## Verification transitions

| Transition | Step | Required evidence | Result |
| --- | --- | --- | --- |
| Mint PortalKey | [2](steps/02-mint-portal.md) | Verified community files, a `group_label`, and fresh group entropy | Secret `portal.key` containing a `PortalKey` |
| Turn portal key | [3](steps/03-turn-portal-key.md) | Validated secret `portal.key` | `PortalKey` ready for discovery |
| Accept discovery | [8](steps/08-open-slots.md), [9](steps/09-observe-and-hand-off.md) | Integrity, group-membership, binding, and replay checks | Bootstrap from a member of the group |
| Accept knock | [10](steps/10-knock.md) | Knock authentication under a live window's key that has answered no knock | Reply proving the window key; source admitted to the handshake |
| Issue tunnel credential | [11](steps/11-handshake.md) | Fresh key generation | Per-tunnel credential and locally retained private key |
| Authenticate tunnel | [11](steps/11-handshake.md), [12](steps/12-authorize-and-agree-time.md) | Leaf validation, live possession, a verified `run_block` of `required_contiguous_rounds` rounds, and connection-bound proofs under the tunnel key | Authenticated connection tied to its bootstrap and roles |
| Agree time | [12](steps/12-authorize-and-agree-time.md) | Authenticated time exchange on that connection | Time basis for action validation |
| Release action | [13](steps/13-carry-actions.md) | Authorized connection and a valid action under its basis | Request exposed to the application |
| Close | [14](steps/14-retire-and-close.md) | Transport and credential lifecycle rules | Closed connection and retired resources |

Failed checks leave the next state unavailable and produce an explicit local
failure.

## Error and state contract

Local failure categories are `InvalidPortalKey`, `ClockUnavailable`,
`InvalidMessage`, `InvalidState`, `DiscoveryAuthenticationFailed`,
`PeerNotAuthorized`, `CredentialInvalid`, `PublicationInactive`,
`ConnectionBindingFailed`, `InvalidNegotiation`, `KnockRejected`,
`CapacityExceeded`, and `DeadlineExceeded`. They describe semantics, not frozen
Rust names. A pitcher reports a rejected knock only locally. Errors and
telemetry redact secrets, opened bootstrap bodies, knock material, and proofs.

```text
PortalKeyValidated -> PortalOpened -> DiscoveryAuthenticated -> KnockAnswered -> PeerTlsAuthenticated
            -> CatcherAuthorized -> PitcherAuthorized
            -> ConfirmationValidated -> ApplicationReady -> Closed
```

The pitcher uses its registered publication in place of received discovery,
and a valid knock in place of a received reply. Each peer records only
transitions justified by evidence it verified; the two views progress
asynchronously. Discovery handoffs, verified TLS peers, and ready sessions are
distinct types or private construction boundaries. Pending states time out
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
| T4 Tunnel binding | Every authenticated tunnel has valid leaf credentials, live private-key possession, and matching roles, bootstrap context, and connection-bound proofs under the tunnel key. |
| T5 Credential freshness | Distinct new-tunnel issuances use independently generated keys; key access and retirement follow the lifecycle rules. |
| T6 Action authorization | Every released action has an authorized connection and passes the action checks against its negotiated basis. |
| T7 Material placement | The group secret and private keys remain local; pitches carry the specified bootstrap and sealing. |
| T8 Adversarial safety | Each reachable state under adversarial discovery or handshake input preserves T2-T7, T9, and T10; rejection and loss of availability remain possible. |
| T9 Dropspot binding | Every counted pitch was opened under the index of the Dropspot it was read from; a pitch copied to another Dropspot never opens there. |
| T10 Pitcher silence | A pitcher replies only to direct contact that proves the preshared trust, and every byte of a knock is indistinguishable from random to anyone without the keys. |
| T11 Run authorization | Every ready session has a pitcher-verified `run_block` of `required_contiguous_rounds` contiguous rounds, each record matching the `knock_material` the pitcher kept for that round, bound to the knock, publication, bootstrap, and connection. |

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
| Authority services denied; Dropspot and peer reachable | Discovery, time exchange, and an action succeed with zero authority-service requests | all | T1 |
| Tampered addresses, nonce, round, or witnessed time; a pitch from another group | No candidate | 8 | T3, T7 |
| Pitch copied from one Dropspot to another | Fails to open at the second | 8 | T3, T9 |
| Sealed pitches compared with random slots | The randomness check in [step 5](steps/05-seal-pitches.md) passes | 5 | T7 |
| Pitch malformed after opening | No candidate | 8 | T7, T8 |
| One round opened from `quorum_dropspot_count` distinct Dropspots | Observed round; a second pitch from one Dropspot adds nothing | 9 | T3 |
| Lingering pitches of earlier rounds | Form or extend only old runs; never break a current run | 9 | T3 |
| Pitcher restart, which begins a new publication | Discovered again on the new publication's axis | 4, 9 | T3 |
| Missing, malformed, noncontiguous, or mismatched `run_block` | No ready session | 12 | T11 |
| `required_contiguous_rounds` contiguous records, each holding its round's `knock_material` | Pitcher verifies the block before authorization proceeds | 12 | T11 |
| Knock with failed authentication, for a window no longer live, or for a window that already answered | Pitcher sends nothing | 10 | T10 |
| Knock delivered to a location other than the pitcher | Recipient holds only the catcher's address and one opaque packet | 10 | T10 |
| Pitch replayed after its publication retires or its pitcher restarts | No ready tunnel | 10, 12 | T3, T4 |
| Missing catcher leaf, wrong EKU, or leaf outside the skew-bounded interval | Rejected before release | 11 | T2, T4 |
| Two sequential and two concurrent connections on one listener | Distinct leaf keys; valid role-specific leaves | 11 | T5 |
| A peer outside the group over valid mutual TLS | Opening exchange fails | 12 | T2, T4 |
| Publication expires between stages 1 and 3, or nonce registration conflicts | No ready tunnel | 12 | T3, T4 |
| Proof copied to another connection or the opposite direction | Verification fails | 12 | T4 |
| Changed timestamp, duplicate header, wrong method, path, or order, or wrong final proof | Opening fails; nothing released | 12 | T4, T6 |
| Same connection and binding inputs at both peers | Equal exporter and proof bytes | 12 | T4 |
| Context change in nonce, round key, or bootstrap | Prior proof fails | 12 | T4 |
| Publication retirement races the pitcher's readiness commit | Retirement first rejects; readiness first keeps the connection's own deadline | 12, 14 | T3, T4 |
| `Portal` retirement races readiness or action release | Operations after retirement fail, even with a live old `Arc` | 14 | T2, T6, T8 |
| Untrusted clock, portal replacement, credential deadline, entropy failure, or resource cap | Explicit failure or close with gated application state | all | T5, T8 |
