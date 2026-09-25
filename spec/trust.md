# Portal trust contract

This contract states the security requirements that hold across every
[step](index.md#process). Each step file carries its own concrete checks.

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
- A pitch is sealed to its catcher's public encryption key and signed with the
  pitcher's private signing key. Its protected content binds the dial
  addresses, peer selection, and session nonce as one bootstrap context.
- Every pitch is bound to the Dropspot index it is written to and opens only
  when read from that index.
- Every byte of a pitch is indistinguishable from random to anyone without the
  keys, so a Dropspot cannot tell which slots hold pitches.
- An accepted handoff has passed recipient, integrity, sender-authorization,
  and replay checks.

## Direct contact and tunnels

- Direct contact begins with a knock that proves the preshared trust. A pitcher
  sends nothing in response to contact that does not, and a catcher dials only
  literal addresses taken from a pitch.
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
| Authenticate tunnel | [11](steps/11-handshake.md), [12](steps/12-authorize-and-agree-time.md) | Credential validation, live possession, and connection-bound authorization | Authenticated connection tied to its discovery context and roles |
| Agree time | [12](steps/12-authorize-and-agree-time.md) | Authenticated time exchange on that connection | Time basis for action validation |
| Release action | [13](steps/13-carry-actions.md) | Authorized connection and a valid action under its basis | Request exposed to the application |
| Close | [14](steps/14-retire-and-close.md) | Transport and credential lifecycle rules | Closed connection and retired resources |

Failed checks leave the next state unavailable and produce an explicit local
failure.

## Error and state contract

Local failure categories are `InvalidTrustProfile`, `ClockUnavailable`,
`InvalidMessage`, `DiscoveryAuthenticationFailed`,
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

Bare-metal execution means execution without an operating system. This
repository ships hosted adapters today: Tokio supplies execution and timers,
quinn supplies QUIC, operating-system sockets supply networking, and system
entropy supplies randomness. The clock is the only capability trait currently
exposed by the library. This is not evidence that the current adapters execute
without an operating system.

This repository owns Portal protocol behavior and cryptographic verification,
credential and session state, and the hosted adapter composition. The
downstream rescue kernel owns boot, hardware drivers, scheduling, and platform
integration. Further capability boundaries are designed when that kernel
states what it can supply.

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
| T10 Pitcher silence | A pitcher emits nothing in response to direct contact that does not prove the preshared trust. |

Each proof states its algorithms, encodings, compromise assumptions, clock and
storage model, and imported TLS/QUIC guarantees. Authentication correspondence
is conditional on the specified keys staying uncompromised; discovery
confidentiality assumes the catcher's decryption key stays secret over the
observation period. VALE work selects the tool and code target, maps the
transitions to preconditions and postconditions, and records which obligations
are proved and which are assumed. Tests and proofs are separate artifacts.

## Acceptance matrix

| Case | Required result | Step | Obligation |
| --- | --- | --- | --- |
| Authority services denied; Dropspot and peer reachable | Discovery, time exchange, and an action succeed with zero authority-service requests | all | T1 |
| Tampered addresses, name, nonce, round, or witnessed time; wrong recipient; forged sender | No candidate | 8 | T3, T7 |
| Pitch copied from one Dropspot to another | Fails to open at the second | 8 | T3, T9 |
| Sealed pitches compared with random slots | Indistinguishable under the stated statistical check | 5 | T7 |
| Pitch malformed after opening | No candidate | 8 | T7, T8 |
| One round opened from ceil(q x N) distinct Dropspots | Observed round; a second pitch from one Dropspot adds nothing | 9 | T3 |
| Lingering pitches of earlier rounds | Form or extend only old runs; never break a current run | 9 | T3 |
| Pitcher restart, which begins a new publication | Discovered again on the new publication's axis | 4, 9 | T3 |
| Knock with failed authentication, a stale or reused nonce, or a wrong destination | Pitcher sends nothing | 10 | T10 |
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
