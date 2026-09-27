# Portal Vocabulary

This is the canonical vocabulary for the Portal contracts. The roles are
pitcher and catcher; no other role names are used.

## Objects

- **Portal**: a software participant that owns a provisioned identity, trust
  profile, channel grants, publications, and direct tunnels. A Portal is a
  peer in the Portal protocol. It may carry the capabilities of both roles,
  and acts as exactly one role in any one rendezvous at a time.
- **Rendezvous**: one pitcher and one catcher finding each other under one
  channel grant. The grant's ordered identity pair names which portal pitches.
- **Community manifest**: the versioned setting definition for one community,
  one canonical byte string defined by [manifest.md](manifest.md). It supplies
  Community and Protocol values and bounds for Local values.
- **Pitcher**: in a rendezvous, the portal that wants to be found. It writes to
  Dropspots and never reads them. In the tunnel it is the TLS server.
- **Catcher**: in a rendezvous, the portal that looks for the pitcher. It reads
  Dropspots and never writes to them. In the tunnel it is the TLS client.
- **Dropspot**: one shared store holding M slots of S bytes. It supports
  exactly two operations: write one slot-sized value to a slot it chooses
  uniformly at random, and read all of its slots. It is not a Portal and does
  not authenticate, decrypt, or authorize Portal peers.
- **Community**: one agreed set of parameters, fixed by its minted community
  manifest, including the ordered list of N Dropspots. Anyone who adopts the
  manifest joins the community.
- **Community parameters**: exactly the settings marked Community in the
  [Settings table](index.md#settings); every Portal and Dropspot in the
  community uses them identically. The [core parameters](index.md#core-parameters)
  are the subset used by discovery.
- **Dropspot index**: a Dropspot's position in the community's list. Requests
  are addressed to an index, and pitches are bound to one.
- **Dropspot server target**: one network target mapped to one Dropspot index
  and its storage. Targets SHOULD be placed in separate fault domains.
- **Dropspot fault domain**: one or more targets subject to a common failure or
  control point. A failure removes every index in that domain, and a controller
  can act across those indices. Targets in one domain remain distinct Dropspot
  indices; quorum counts indices, not domains.
- **Slot**: one S-byte cell of a Dropspot. Every slot starts as random bytes,
  so a written slot cannot be told apart from an unwritten one.
- **Dropspot snapshot**: the M slots returned by one read, in slot order.
- **Pitch**: one sealed message from a pitcher, exactly one slot in size and
  bound to one Dropspot index. Every byte is indistinguishable from random to
  anyone without the keys.
- **Publication**: one sequence of rounds from a pitcher, with one bootstrap and
  one publication nonce. Each publication is an independent axis; a pitcher may run
  several in parallel, and a restart begins a new one.
- **Round**: one numbered emission within a publication: one pitch per
  Dropspot, each bound to the Dropspot it is written to, sharing one round
  number and one witnessed time. Each pitch carries its index-specific share
  of that round's `KM`; a quorum of distinct shares reconstructs `KM`. The
  round number is the round's coordinate on its publication's axis, starting
  at 0.
- **Poll**: one read of every Dropspot in the community by a catcher.
- **Quorum**: ceil(q x N) distinct Dropspot indices, where q is the community's
  quorum fraction.
- **Observed round**: a round whose `KM` the catcher has reconstructed from
  correctly opened pitches at a quorum of distinct Dropspot indexes.
- **Contiguous run**: a sequence of observed rounds of one publication that
  satisfies the contiguity rule. A catcher keeps a set of runs per publication.
- **Knock**: the first packet a catcher sends directly to a pitcher. The dial
  is the knock and the pitcher's reply.

## Handoffs

- **Local publication handoff**: `announce` registers and returns a
  `PublicationHandle` and starts emission: one round every T while the
  publication is active. It completes at the dispatch boundary of the first
  round. Runtime-owned execution carries the writes through completion;
  per-write outcomes are publication telemetry. Handle retirement or
  final-owner drop retires the publication and stops emission.
- **Discovery handoff**: the most recent pitch in a run of P contiguous
  observed rounds, made available for a knock. `discover` produces an
  `AuthenticatedDiscovery` for the final round, retaining its canonical
  bootstrap `B`, reconstructed `KM`, and verified peer-policy evidence, plus
  the quorum shares and signatures for the P-round suffix. `connect` consumes
  that handle and sends the contiguous share block for pitcher verification.
- **Direct contact**: `connect` sends the knock and begins the tunnel
  handshake only after a valid reply. The pitcher answers only a valid knock.
- **Active tunnel handoff**: `connect` or `accept` produces the active catcher
  or pitcher tunnel used by request operations. `close` completes the tunnel
  lifecycle.

The local handoff belongs to the pitcher of a rendezvous and the discovery handoff to
its catcher; a portal never holds both for the same rendezvous. Each operation
owns one handoff boundary and passes its result to the next operation.

## State

`PortalSessionState` is a compatibility summary with the variants `Ready`,
`Announced`, `Discovered`, `Connected(Catcher | Pitcher)`, and `Closed`.
Phase-owned handoffs carry operational authority.

## Terms

- **Dispatch boundary**: the point at which all N writes of a round have been
  launched in parallel.
- **Fire-and-forget**: runtime-owned execution launched at the dispatch
  boundary, with write outcomes retained as telemetry and no retransmission.
- **Witnessed time**: the pitcher's own clock when it emits a round. It is
  compared only with other witnessed times from the same pitcher.
- **Gap limit**: G, the largest allowed difference between the witnessed
  times of two consecutive rounds in a contiguous run.
- **Handoff**: phase-owned data transferred to the operation that follows it.
- **Telemetry**: per-write or per-attempt outcome data that supports
  observation and diagnosis.
- **Test watchdog**: an external failure supervisor around an explicit async
  state; explicit signals establish success, while the watchdog reports a
  stalled state.

## Tunnel identity

- **Minting**: provisioning a portal's own credentials, peer trust, and
  verification policy before runtime operation.
- **Preshared trust**: the key material two portals hold before a rendezvous:
  X.509 identities under a shared root, the catcher's X25519 key each pitch is
  sealed to, the pitcher's Ed25519 key each pitch is signed with, and the
  channel secret. [Step 2](steps/02-mint-portal.md) provisions it.
- **Provisioning authority**: an issuer used at minting, whose public trust
  material supports local runtime verification.
- **Trust anchor**: locally trusted public verification material.
- **Portal identity credentials**: the portal's own identity certificate and
  private signing capability.
- **Peer trust**: public verification material and the identities and roles
  authorized by local policy.
- **Delegation authority**: permission for a portal identity to issue tunnel
  certificates under the selected credential profile.
- **Discovery encryption keypair**: a recipient's public encryption key and
  corresponding private decryption capability.
- **Sender signature**: evidence produced with a private signing key and
  checked with the corresponding public verification key.
- **Ephemeral tunnel credential**: a fresh per-tunnel keypair and certificate
  for its public key, signed by the portal's identity private signing key.
  The private key remains portal-local.
- **Channel grant**: locally provisioned authorization for an ordered
  catcher/pitcher identity pair, channel secret, and id/domain.
- **Active publication**: locally owned bootstrap and intended peer grant,
  registered before dispatch and retained for its authorization lifetime.
- **TLS exporter**: connection-specific keying material derived by the TLS
  implementation from a completed handshake and an application label/context.
- **Bootstrap** (`B`): the dial addresses, identity selection, and
  publication nonce needed to begin a direct tunnel.
- **Connection binding**: verifiable association of Portal authorization and
  discovery context with a particular authenticated transport connection.
- **Runtime trust independence**: local verification of discovery, tunnel
  establishment, and tunnel use from mint-time provisioning and peer evidence.
- **Portal hash**: the SHA-256 digest of the exact provisioned portal identity
  certificate DER; peer policy uses this digest as the portal's verifiable
  identity selector.

The [trust contract](trust.md) owns these roles' security requirements; the
[steps](index.md#process) define their concrete realization.
