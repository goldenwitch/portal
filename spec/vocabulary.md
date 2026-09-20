# Portal Vocabulary

This is the canonical vocabulary for Portal lifecycle and board announcement
contracts.

## Handoffs

- **Local publication handoff**: `announce` registers and returns a
  `PublicationHandle`, dispatches the local `RendezvousContext` to the board
  in parallel, and completes at the dispatch boundary. Runtime-owned execution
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

- **Dispatch boundary**: the point at which all intended board writes have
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
