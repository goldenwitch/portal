# Portal Vocabulary

This is the canonical vocabulary for Portal lifecycle and dropspot announcement
contracts.

## Objects

- **Portal**: a software participant that owns a provisioned identity, trust
  profile, channel grants, publications, and direct tunnels. A Portal is a
  peer in the Portal protocol.
- **Dropspot**: one rendezvous endpoint with its own slots. It accepts opaque
  fixed-size packet writes and returns snapshots of its slots. It is not a
  Portal and does not authenticate, decrypt, or authorize Portal peers.
- **Community**: the configured collection of dropspots used by discovery.
  The standard community has 16 dropspots, indexed `0..15` by
  `DropspotEndpoint`. This index routes requests within the community; Portal
  identity uses Portal trust credentials and the Portal hash.
- **Dropspot endpoint**: the transport endpoint serving one dropspot.
- **Dropspot server target**: the transport configuration entry mapped to one
  dropspot. Its address identifies the reference process that carries that
  dropspot's requests. Each target is one community member and one fault domain.
- **Dropspot fault domain**: one Dropspot server target, its listener, and its
  storage state. A fault-domain failure removes that target while the other
  community members remain available.
- **Slot**: one replaceable storage cell owned by a dropspot. Each standard
  dropspot has 16 slots. A write selects one slot at random on the dropspot side;
  a read currently returns all occupied slots for that dropspot.
- **Dropspot packet**: one opaque fixed-size value stored in a Dropspot slot. The
  standard packet size is 64 KiB.
- **Dropspot snapshot**: the complete set of occupied Dropspot slots returned for
  one dropspot.
- **Quorum**: the authenticated set of contiguous discovery rounds whose
  observations use distinct Dropspot endpoints and agree on the protected
  rendezvous payload.

## Handoffs

- **Local publication handoff**: `announce` registers and returns a
  `PublicationHandle`, dispatches the local `RendezvousContext` to the community's
  dropspots in parallel, and completes at the dispatch boundary. Runtime-owned execution
  carries the writes through completion; per-write outcomes are publication
  telemetry. Handle retirement or final-owner drop retires the nonce.
- **Peer handoff**: `discover` produces an `AuthenticatedDiscovery` retaining
  the canonical bootstrap `B` and verified peer-policy evidence; `connect`
  consumes that handle.
- **Active tunnel handoff**: `connect` or `accept` produces the active client
  or server tunnel used by request operations. `close` completes the tunnel
  lifecycle.

The local and peer handoffs are independent and may coexist. Each operation
owns one handoff boundary and passes its result to the next operation.

## State

`PortalSessionState` is a compatibility summary with the variants `Ready`,
`Announced`, `Discovered`, `Connected(Client | Server)`, and `Closed`.
Phase-owned handoffs carry operational authority.

## Terms

- **Dispatch boundary**: the point at which all intended dropspot writes have
  been launched in parallel.
- **Fire-and-forget**: runtime-owned execution launched at the dispatch
  boundary, with write outcomes retained as telemetry.
- **Handoff**: phase-owned data transferred to the operation that follows it.
- **Telemetry**: per-write or per-attempt outcome data that supports
  observation and diagnosis.
- **Test watchdog**: an external failure supervisor around an explicit async
  state; explicit signals establish success, while the watchdog reports a
  stalled state.

## Tunnel identity

- **Minting**: provisioning a portal's own credentials, peer trust, and
  verification policy before runtime operation.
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
  operator/endpoint identity pair, channel secret, id/domain, and quorum width.
- **Active publication**: locally owned bootstrap and intended peer grant,
  registered before dispatch and retained for its authorization lifetime.
- **TLS exporter**: connection-specific keying material derived by the TLS
  implementation from a completed handshake and an application label/context.
- **Rendezvous bootstrap**: the route, identity selection, and session nonce
  needed to begin a direct tunnel.
- **Connection binding**: verifiable association of Portal authorization and
  discovery context with a particular authenticated transport connection.
- **Runtime trust independence**: local verification of discovery, tunnel
  establishment, and tunnel use from mint-time provisioning and peer evidence.
- **Portal hash**: the SHA-256 digest of the exact provisioned portal identity
  certificate DER; peer policy uses this digest as the portal's verifiable
  identity selector.

The [trust contract](trust.md) owns these roles' security requirements; the
[authentication profile](authentication.md) defines their concrete realization.
