# Portal trust contract

This contract states the security requirements that hold across every
[step](index.md#steps). Each step file carries its own concrete checks.

## Runtime trust independence

Minting provisions the credentials, public trust, and verification policy that
let portals authenticate discovery, establish direct tunnels, and authorize
tunnel use. Minting may rely on a well-known certificate authority. After
minting, every verification decision uses local provisioning, local
environmental inputs, and evidence received from the peer. Verification keeps
working while provisioning authorities, certificate distribution services,
online revocation services, and external time services are unreachable.

## Discovery

The Dropspot is hostile storage and delivery. Whoever runs it can inspect slot
contents and traffic metadata, and can drop, replace, replay, reorder, or
withhold slot contents, or present different contents to different readers.
Discovery acceptance relies on cryptographic verification and local policy.
Dropspot availability remains a delivery assumption.

- Within a rendezvous, a pitcher writes to Dropspots and accepts no input from
  them, so a hostile Dropspot has no channel into its pitching. A catcher reads
  Dropspots and writes nothing to them, so no Dropspot holds anything that ties
  a catcher to a pitcher. A portal may pitch in one rendezvous and catch in
  another, never both in the same rendezvous.
- A pitch is HPKE-sealed to its catcher's public encryption key and signed with
  the pitcher's private signing key. Its cryptographic context binds the
  community hash, channel grant, portal identities and discovery keys, and
  Dropspot index. Its encrypted payload carries the `bootstrap`, round,
  witnessed time, and index-specific `knock_material` share as defined in [step 5](steps/05-seal-pitches.md).
- Each pitch carries one index-specific share of its round's `knock_material`.
  A round's `knock_material` is reconstructable only from a quorum of distinct
  index shares; shares
  from different rounds never combine toward one round's quorum.
- Every pitch is bound to the Dropspot index it is written to and opens only
  when read from that index.
- Every byte of a pitch is indistinguishable from random to anyone without the
  keys, so a Dropspot cannot tell which slots hold pitches.
- An accepted handoff has passed recipient, integrity, sender-authorization,
  and replay checks.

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

- Direct contact begins with a knock that proves the preshared trust. A knock
  that reaches the wrong location reveals only the catcher's own address and
  one opaque packet. A pitcher silently reads every knock and replies only to
  one that proves the preshared trust, and a catcher dials only literal
  addresses taken from a pitch.
- Before a session becomes ready, the pitcher verifies a connection-bound
  block containing exactly `required_contiguous_rounds` contiguous round
  records. Each record has a quorum of distinct index-bound pitches and proof
  that the catcher correctly opened each pitch with its provisioned decryption
  key. Pitch signatures alone do not prove decryption.
- Each tunnel uses freshly issued, role-specific credentials. Mutual TLS proves
  live possession of the leaf key for the expected portal hash; a copied
  certificate without its key is insufficient.
- Connection-bound proofs tie both directions to the discovery context, the
  roles, and the channel grant. Both peers establish authorization before
  exposing application operations.

## Verification transitions

| Transition | Step | Required evidence | Result |
| --- | --- | --- | --- |
| Mint | [2](steps/02-mint-portal.md) | Authenticated provisioning bundle and consistent policy | Locally usable identity, discovery credentials, and peer trust |
| Accept discovery | [8](steps/08-open-slots.md), [9](steps/09-observe-and-hand-off.md) | Recipient, integrity, sender authorization, binding, and replay checks | Bootstrap associated with locally authorized pitcher policy |
| Accept knock | [10](steps/10-knock.md) | Knock authentication, a fresh unused nonce, and a matching destination | Reply proving the round key; handshake permitted |
| Issue tunnel credential | [11](steps/11-handshake.md) | Local signing permission and fresh key generation | Per-tunnel credential and locally retained private key |
| Authenticate tunnel | [11](steps/11-handshake.md), [12](steps/12-authorize-and-agree-time.md) | Credential validation, live possession, a verified share block of `required_contiguous_rounds` rounds, and connection-bound authorization | Authenticated connection tied to its discovery context and roles |
| Agree time | [12](steps/12-authorize-and-agree-time.md) | Authenticated time exchange on that connection | Time basis for action validation |
| Release action | [13](steps/13-carry-actions.md) | Authorized connection and a valid action under its basis | Request exposed to the application |
| Close | [14](steps/14-retire-and-close.md) | Transport and credential lifecycle rules | Closed connection and retired resources |

Failed checks leave the next state unavailable and produce an explicit local
failure.

## Error and state contract

Local failure categories are `InvalidTrustProfile`, `ClockUnavailable`,
`InvalidMessage`, `InvalidState`, `DiscoveryAuthenticationFailed`,
`PeerNotAuthorized`, `CredentialInvalid`, `PublicationInactive`,
`ChannelBindingFailed`, `InvalidNegotiation`, `KnockRejected`,
`CapacityExceeded`, and `DeadlineExceeded`. They describe semantics, not frozen
Rust names. A pitcher reports a rejected knock only locally. Errors and
telemetry redact secrets, opened bootstrap bodies, knock material, and proofs.

```text
Provisioned -> DiscoveryAuthenticated -> KnockAnswered -> PeerTlsAuthenticated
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

Verification assumes authentic provisioning, protected private credentials,
secure local entropy, the selected cryptographic guarantees, and the specified
behavior of the local clock and storage. Credential compromise is modeled
explicitly for affected identities. Availability additionally requires
delivery and direct connectivity: a Dropspot can prevent delivery, and a peer
can refuse a handshake. Security must hold under those conditions; progress
claims state their delivery and scheduling assumptions separately.

## Proof obligations

| ID | Obligation |
| --- | --- |
| T1 Local verification | Fixed provisioning, local environmental inputs, and Dropspot/direct-peer evidence determine verification outcomes independently of authority-service availability. |
| T2 Trust confinement | Every accepted identity is authorized by locally provisioned policy; received evidence selects and satisfies that policy. |
| T3 Discovery authenticity | Every accepted handoff satisfies the recipient, integrity, sender-authorization, and replay checks. |
| T4 Tunnel binding | Every authenticated tunnel has valid delegated credentials, live private-key possession, and matching roles, bootstrap context, and connection-bound authorization. |
| T5 Credential freshness | Distinct new-tunnel issuances use independently generated keys; key access and retirement follow the lifecycle rules. |
| T6 Action authorization | Every released action has an authorized connection and passes the action checks against its negotiated basis. |
| T7 Material placement | Private credentials remain local; pitches carry the specified bootstrap and sealing; public chain material is exchanged directly. |
| T8 Adversarial safety | Each reachable state under adversarial discovery or handshake input preserves T2-T7, T9, and T10; rejection and loss of availability remain possible. |
| T9 Dropspot binding | Every counted pitch was opened under the index of the Dropspot it was read from; a pitch copied to another Dropspot never opens there. |
| T10 Pitcher silence | A pitcher replies only to direct contact that proves the preshared trust, and every byte of a knock is indistinguishable from random to anyone without the keys. |
| T11 Run authorization | Every ready session has a pitcher-verified block of `required_contiguous_rounds` contiguous rounds, with a quorum of distinct index-bound pitches and catcher-key opening proofs for each round, bound to the knock, publication, grant, identities, bootstrap, and connection. |

Each proof states its algorithms, encodings, compromise assumptions, clock and
storage model, and imported TLS/QUIC guarantees. Authentication correspondence
is conditional on the specified keys staying uncompromised; discovery
confidentiality assumes the catcher's decryption key stays secret over the
observation period. A formal proof identifies its proof system and target
specification or implementation, maps transitions to preconditions and
postconditions, and records which obligations it proves and which it assumes.
Tests and proofs are separate artifacts.

## Acceptance matrix

| Case | Required result | Step | Obligation |
| --- | --- | --- | --- |
| Authority services denied; Dropspot and peer reachable | Discovery, time exchange, and an action succeed with zero authority-service requests | all | T1 |
| Tampered addresses, name, nonce, round, or witnessed time; wrong recipient; forged sender | No candidate | 8 | T3, T7 |
| Pitch copied from one Dropspot to another | Fails to open at the second | 8 | T3, T9 |
| Sealed pitches compared with random slots | Test and acceptance threshold pending in [step 5](steps/05-seal-pitches.md) | 5 | T7 |
| Pitch malformed after opening | No candidate | 8 | T7, T8 |
| One round opened from `quorum_dropspot_count` distinct Dropspots | Observed round; a second pitch from one Dropspot adds nothing | 9 | T3 |
| Lingering pitches of earlier rounds | Form or extend only old runs; never break a current run | 9 | T3 |
| Pitcher restart, which begins a new publication | Discovered again on the new publication's axis | 4, 9 | T3 |
| Missing, malformed, noncontiguous, or subquorum `knock_material_share_block` | No ready session | 12 | T11 |
| `required_contiguous_rounds` contiguous records, each with a quorum of distinct pitches and correct-opening proofs | Pitcher verifies the block before authorization proceeds | 12 | T11 |
| Knock with failed authentication, a stale or reused nonce, or a wrong destination | Pitcher sends nothing | 10 | T10 |
| Knock delivered to a location other than the pitcher | Recipient holds only the catcher's address and one opaque packet | 10 | T10 |
| Pitch replayed after its publication retires or its pitcher restarts | No ready tunnel | 10, 12 | T3, T4 |
| Valid chain from another portal under the same root | Rejected | 11 | T2, T4 |
| Missing catcher leaf, wrong EKU, invalid path, or credential outside the skew-bounded interval | Rejected before release | 11 | T2, T4 |
| Two sequential and two concurrent connections on one listener | Distinct leaf keys; valid role-specific chains | 11 | T5 |
| Wrong channel key or unauthorized grant over valid mutual TLS | Opening exchange fails | 12 | T2, T4 |
| Publication expires between stages 1 and 3, or nonce registration conflicts | No ready tunnel | 12 | T3, T4 |
| Proof copied to another connection or the opposite direction | Verification fails | 12 | T4 |
| Changed timestamp, duplicate header, wrong method, path, or order, or wrong final proof | Opening fails; nothing released | 12 | T4, T6 |
| Same connection and binding inputs at both peers | Equal exporter and proof bytes | 12 | T4 |
| Context change in name, nonce, grant, identity, or bootstrap | Prior proof fails | 12 | T4 |
| Publication retirement races the pitcher's readiness commit | Retirement first rejects; readiness first keeps the connection's own deadline | 12, 14 | T3, T4 |
| Snapshot retirement races readiness or action release | Operations after retirement fail, even with a live old `Arc` | 14 | T2, T6, T8 |
| Untrusted clock, profile replacement, credential deadline, entropy failure, or resource cap | Explicit failure or close with gated application state | all | T5, T8 |
