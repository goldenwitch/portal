# Portal trust contract

## Runtime trust independence

Minting provisions the credentials, public trust, and verification policy that
enable portals to authenticate discovery, establish direct tunnels, and
authorize tunnel use. Minting may rely on a well-known certificate authority.
After minting, each verification decision uses local provisioning, local
environmental inputs, and evidence received from the peer.

The portal performs certificate issuance, path validation, peer authorization,
and lifecycle checks locally. Required public chain material is provisioned or
presented by the peer during the direct handshake. The verification path remains
operational while provisioning authorities, certificate distribution services,
online revocation services, and external time services are unreachable.

The [vocabulary](vocabulary.md) defines credential roles. This document owns
their security requirements; [Portal](portal.md), [Dropspot](dropspot.md), and
[tunnel](tunnel.md) specify the corresponding interfaces.
The [authentication profile v2](authentication.md) supplies concrete algorithms,
encodings, credential constraints, acceptance predicates, and conformance cases.

## Provisioning

A minted portal has an authenticated local provisioning bundle with these
logical components:

| Component | Contents and purpose |
| --- | --- |
| Own identity | Identity certificate, its portal hash, and private signing capability |
| Issuance authority | Permission for that identity to issue tunnel certificates |
| Peer trust | Public trust anchors and the identities and roles authorized under them by portal hash |
| Discovery credentials | Own private decryption capability, recipients' public encryption keys, and the material needed to authenticate senders |
| Verification policy | Algorithms, delegation constraints, peer selection, validity, clock, and lifecycle rules |

Portals minted under a common authority share a public trust anchor. Each
portal retains its own private credentials. Peer authentication uses public
verification material and locally provisioned authorization constraints.

Encryption and signing have distinct roles. The credential profile defines
their key types and key separation. In an X.509 profile, a portal that issues
tunnel certificates has CA-capable credentials, appropriate path constraints,
and certificate-signing key usage. The profile also defines leaf usages and
the identity/name checks applied by the verifier.

Peer policy binds discovery credentials and selectors to authorized identities
and roles, and selects portals by their portal hashes. A common root establishes
a certification hierarchy; authorization selects the permitted peers within it.
Selectors received during discovery are resolved within that locally provisioned
policy.

## Discovery

The Dropspot is hostile storage and delivery. Whoever runs it can inspect slot
contents and traffic metadata, and can drop, replace, replay, reorder, or
withhold slot contents, or present different contents to different readers.
Discovery acceptance relies on cryptographic verification and local policy.
Dropspot community availability remains a delivery assumption for
community-backed discovery.

Within a rendezvous, a pitcher writes to Dropspots and accepts no input from
them, so a hostile Dropspot has no channel into its pitching. A catcher reads
Dropspots and writes nothing to them, so no Dropspot holds anything that ties a
catcher to a pitcher. A portal may pitch in one rendezvous and catch in
another, but never both in the same rendezvous.

A pitch is sealed to its intended catcher's public encryption key. The catcher
opens it using its private decryption capability. The discovery construction
also authenticates the pitcher: signatures are generated with the pitcher's
private signing key and verified with public verification material authorized
by the catcher's policy.

An authenticated discovery handoff requires recipient, integrity, sender
authorization, and discovery replay-policy checks. Its protected content binds
the dial addresses, peer selection, and session nonce as one bootstrap context. The
chosen construction defines canonical encoding and cryptographic composition.

Every pitch is bound to the Dropspot index it is written to and opens only
when read from that index, so a copy written to another Dropspot contributes
nothing. Every byte of a pitch is indistinguishable from random to anyone
without the keys, so a Dropspot cannot tell which slots hold pitches.

Direct contact begins with a knock that proves the preshared trust. A pitcher
sends nothing in response to contact that does not, and a catcher dials only
literal addresses taken from a pitch. The tunnel handshake follows only a
valid reply.

A pitch carries the bootstrap fields defined by the Portal contract inside its
authenticated sealing. Certificates travel in the direct handshake. Private
credentials remain with their owning portal.

## Tunnel credentials

For each new tunnel, each portal generates a fresh ephemeral keypair
and issues a role-specific certificate for its public key. The portal's identity private
signing key signs that certificate under its provisioned issuance authority.
The certificate and required public chain are presented directly in the TLS
handshake. The ephemeral private key stays local for the credential's defined
lifetime.

Peer policy selects the expected portal by its portal hash. The mutual TLS
handshake then proves possession of the private key for the presented tunnel
credential authorized by that hash; a copied certificate without its matching
private key is insufficient.

Issuance happens before the handshake consumes the server credential. The
issuance scope is a tunnel: two new tunnels accepted on one listener receive
independently generated keypairs and distinct certificates. The lifecycle
profile defines reconnect, resumption, validity, retirement, and destruction.

The catcher validates the pitcher's presented credential against its local
trust and expected pitcher policy, and the pitcher validates the catcher's
against its catcher grants. Acceptance requires all of these conditions:

1. The signature/path, algorithms, usages, and delegation constraints are valid.
2. The certified identity and role are authorized for the discovery handoff.
3. The credential satisfies the locally applied lifecycle and clock policy.
4. The remote peer proves possession of its ephemeral private key in the
   live TLS handshake.
5. Portal authorization binds the discovery context, session nonce, peer/role,
   and the particular authenticated transport connection.

Both peers establish their required authorization before exposing application
operations. Mutual TLS supplies each peer's identity and live possession
evidence. Exporter-bound channel proofs associate both directions with the
discovery handoff, role, and channel grant as specified by the profile.

Public certificates can be copied by observers. Their validation is combined
with live key-possession and connection-binding checks. Fresh issuance and
receiver-enforced credential reuse restrictions are separate lifecycle rules;
the selected profile defines each explicitly.

## Verification transitions

These logical states describe security evidence required at each boundary.
They provide a model for implementation and proof, independently of the public
lifecycle enum.

| Transition | Required evidence | Result |
| --- | --- | --- |
| Mint | Authenticated provisioning bundle and consistent policy | Locally usable identity, discovery credentials, and peer trust |
| Accept discovery | Recipient, integrity, sender authorization, and replay-policy checks | Bootstrap associated with locally authorized peer policy |
| Accept knock | Knock authentication, a fresh unused nonce, and a matching destination | Reply proving the round key; tunnel handshake permitted |
| Issue tunnel credential | Local signing permission and fresh key generation | Per-tunnel credential and locally retained private key |
| Authenticate tunnel | Credential validation, live possession, and connection-bound Portal authorization | Authenticated connection associated with its discovery context and peer/role |
| Agree time | Authenticated time exchange on that connection | Time basis usable for action validation |
| Release action | Authorized connection/role and valid action under its negotiated basis | Request exposed to the application |
| Close | Selected transport and credential lifecycle rules | Closed connection and retired resources |

Failed checks leave the next security state unavailable and produce an explicit
failure outcome. Retry and resource cleanup follow the owning lifecycle.

## Platform boundary

Bare-metal execution means execution without an operating system. This
repository ships hosted adapters today: Tokio supplies execution and
timers, quinn supplies QUIC, operating-system sockets supply networking, and
system entropy supplies randomness. The clock is the only capability trait
currently exposed by the library. This is not evidence that the current
adapters execute without an operating system.

This repository owns Portal protocol behavior and cryptographic verification,
credential and session state, and the hosted adapter composition. The
downstream rescue kernel owns boot, hardware drivers, scheduling, and platform
integration. Further capability boundaries are designed when that kernel
states what it can supply; platform implementation and kernel design remain
downstream responsibilities.

## Environment and lifecycle

Verification assumes authentic provisioning, protected private credentials,
secure local entropy, the selected cryptographic guarantees, and the specified
behavior of the local clock and storage. Credential compromise is modeled
explicitly when assessing the guarantees for affected identities.

Certificate validity uses the chosen initial local-time policy. The subsequent
tunnel time exchange is authenticated under that already established transport
identity. Offline revocation and rotation use locally available policy state;
the provisioning/lifecycle profile defines how updates become effective.

Availability additionally requires delivery and direct connectivity. The Dropspot
can prevent delivery, and network peers can refuse a handshake. Security
verification must preserve authorization under those conditions; progress
claims state their delivery and scheduling assumptions separately.

## Proof obligations

The following obligations identify the intended proof surface for future VALE
work. Model provisioned policy, credentials, untrusted messages, issued keys,
pending handshakes, authenticated connections, and released actions separately.

| ID | Obligation |
| --- | --- |
| T1 Local verification | Fixed provisioning, local environmental inputs, and Dropspot/direct-peer evidence determine verification outcomes independently of authority-service availability. |
| T2 Trust confinement | Every accepted identity is authorized by locally provisioned policy; received evidence selects and satisfies that policy. |
| T3 Discovery authenticity | Every accepted handoff satisfies the selected recipient, integrity, sender-authorization, and discovery replay checks. |
| T4 Tunnel binding | Every authenticated tunnel has valid delegated credentials, live private-key possession, and matching peer/role, bootstrap context, and connection-bound authorization. |
| T5 Credential freshness | Distinct new-tunnel issuances use independently generated keys under the entropy assumption; key access and retirement satisfy the lifecycle policy. |
| T6 Action authorization | Every released action has an authorized connection/role and passes the specified action checks against its negotiated basis. |
| T7 Material placement | Private credentials remain local; pitches carry the specified bootstrap and sealing; public chain material is exchanged directly. |
| T8 Adversarial safety | Each reachable state under adversarial discovery/handshake input preserves T2-T7, T9, and T10; rejection and loss of availability remain possible outcomes. |
| T9 Dropspot binding | Every counted pitch was opened under the index of the Dropspot it was read from; a pitch copied to another Dropspot never opens there. |
| T10 Pitcher silence | A pitcher emits nothing in response to direct contact that does not prove the preshared trust. |

Each proof must state its algorithms, encodings, compromise assumptions, clock
and storage model, and imported TLS/QUIC guarantees. Discovery replay, live
forwarding between connections, credential reuse with key possession, and
action replay are distinct cases. The action policy owns execution multiplicity.

VALE work begins by selecting the tool/version and implementation target, then
mapping the transitions to concrete preconditions and postconditions. Record
which obligations are proved and which are assumptions. Cryptographic primitive
verification, protocol verification, and refinement to the shipped runtime each
have their own evidence and trusted components.

Acceptance tests exercise local verification with a reachable Dropspot and direct
peer while authority and trust-service access is denied and attempts are
observable. Fixtures cover certificate-free Dropspot payloads, pitches copied
between Dropspots, knocks that fail any check, two handshakes on
one listener, wrong peers under a common root, unauthorized delegation, missing
chain data, tampered bootstrap, and cross-connection substitution. Lifecycle
and replay tests use the selected profile. Test results and formal proofs are
recorded as separate verification artifacts.

## Profile and verification artifacts

[Authentication profile v2](authentication.md) defines the concrete realization
of these obligations. Its provisioning parameters make deployment-specific
lifetime, clock, and resource bounds explicit. The action contract owns action
execution multiplicity. The [remediation graph](../remediation.vine) records
profile review, implementation dependencies, and verification artifacts.