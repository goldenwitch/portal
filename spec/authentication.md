# Portal authentication profile v2

This profile instantiates the [trust contract](trust.md). Its requirements
define the wire and verification behavior for Portal v2. `MUST`, `SHOULD`, and
`MAY` have their BCP 14 meanings. Implementations use the referenced standard
cryptographic constructions and verify the composition through the obligations
and conformance cases below.

## Algorithms and roles

| Purpose | Construction |
| --- | --- |
| Identity and tunnel certificates | X.509 v3, P-256 keys, ECDSA with SHA-256 |
| Direct transport | QUIC with TLS 1.3, ALPN `h3`, mutual certificate authentication |
| TLS key exchange | X25519 or secp256r1 ephemeral key exchange |
| TLS cipher suites | TLS_AES_128_GCM_SHA256 or TLS_CHACHA20_POLY1305_SHA256 |
| Discovery encryption | RFC 9180 HPKE Base mode: DHKEM(X25519, HKDF-SHA256) `0x0020`, HKDF-SHA256 `0x0001`, ChaCha20Poly1305 `0x0003` |
| Discovery sender authentication | RFC 8032 Ed25519 signatures, using a dedicated keypair |
| Portal authorization | HMAC-SHA256 keyed by the provisioned channel key, bound to a TLS exporter |
| Digests | SHA-256 |

The **endpoint** is the announcing TLS server. The **operator** is the
discovering TLS client. Those role names have that ordering on both peers.
Each peer owns separate identity-signing, discovery-decryption, and
discovery-signing keys. Each TLS connection uses a new leaf-signing keypair in
each direction and the TLS library's ephemeral key exchange.

## Provisioned profile

`PortalTrustProfile` is an immutable, validated local configuration. Its logical
fields are:

- One root trust anchor and the local CA-capable portal identity certificate
  with its matching private signing capability.
- The local canonical name, X25519 discovery private key, and Ed25519 discovery
  signing key; the corresponding public keys are checked on construction.
- Peer policy records indexed by canonical `server_name`. Each record contains
  the expected endpoint identity certificate portal hash, its X25519 encryption and
  Ed25519 verification keys, and permitted channel/role relationships.
- For accepting roles, records mapping permitted operator identity certificate
  digests to their canonical names, discovery public keys, and channel grants.
- Channel grants containing id, domain, 32-byte secret, quorum width in
  `1..=4` (`DROPSPOT_SLOT_COUNT / 4` for the standard Dropspot), and the authorized
  ordered operator/endpoint identity pair. A secret is provisioned for that
  pair and grant; grant selection uses local policy.
- Explicit lifecycle and resource parameters described below, and a local clock
  interface that can report an unavailable or untrusted time sample.

A canonical name is an ASCII lowercase DNS name of 1..253 bytes, with labels
of 1..63 letters, digits, or hyphens; labels start and end with a letter or
digit. The final label contains a letter. Provisioning rejects wildcard,
trailing-dot, IP-literal, and noncanonical forms. Such names are local identity
selectors and need not be resolved through DNS. The separate route is a socket
address. A portal may have permitted roles in multiple records, but each
selected channel and role resolves to one expected identity/key mapping.

The `Arc<PortalTrustProfile>` used by discovery, session, and the associated
client/server TLS configuration MUST be the same validated configuration
snapshot. Session construction fails on a mismatch or missing grant. Mutable
publication state and protocol state belong to their respective runtime owners.
Secret-bearing objects provide redacted diagnostics and expose signing,
decryption, or MAC capabilities to consumers with the necessary scope.

`server_name` is the sole bootstrap identity selector. For the client it selects
the expected server policy, supplies SNI, and is checked against the server SAN.
For the server SNI selects the local service identity. The client identity is
independently checked from the authenticated client chain against the local
operator grant. Both roles then check their selected grant against the bootstrap
and connection. Certificate digests used internally are derived evidence;
the bootstrap contains no additional peer identifier.

Provisioning validates key/certificate matches, chain and delegation constraints,
unique mappings, matching root, explicit policy parameters, and quorum width in
`1..=4`, bounded by `DROPSPOT_SLOT_COUNT / 4`. Ambiguous mappings or unsupported
cryptography produce
`InvalidTrustProfile` before network activity.

### API ownership

The public boundaries carry the following inputs and evidence. Concrete Rust
type names may follow repository conventions while preserving these contracts:

| Boundary | Inputs | Output and ownership |
| --- | --- | --- |
| Profile construction | Provisioned material, validated policy parameters, local clock capability | `Arc<PortalTrustProfile>` or a construction error |
| Dropspot community provider construction | `DropspotCommunityConfig`, `Arc<PortalTrustProfile>` | `DropspotRendezvousProvider::from_config` retaining the exact profile snapshot |
| Session construction | Discovery provider, selected channel grant, same profile snapshot | Session whose role/handoff checks use that grant |
| Announcement | Local bootstrap and intended operator grant | `PortalSession::announce` returning a `PublicationHandle`; the session retains its owner through expiry or explicit retirement while dispatch runs independently |
| Discovery | Selected endpoint/channel policy | `PortalSession::discover` returning one `AuthenticatedDiscovery` handle retaining `B` and the verified peer-policy association |
| Listener construction | Profile snapshot and local canonical service name | Listener owning per-handshake issuance, client-certificate validation, and admission limits |
| Outbound connection | `AuthenticatedDiscovery`, channel grant, profile snapshot | `PortalClientSession::connect` consuming the handle for one connection attempt with its own client credential and expected endpoint policy |
| Accepted connection | Listener-issued incoming handle plus the selected publication/grant | Server session after peer/grant checks and the opening exchange |

`PeerDiscovery::profile` reports the provider's retained profile when one is
available. `PortalSession::new` requires that reported `Arc` to satisfy
`Arc::ptr_eq` with the session profile. A test-only or otherwise explicitly
profile-less injected provider may return `None`; the pointer check is then
skipped and the provider is responsible for maintaining the same-profile
invariant.

The currently exposed `PublicationRegistry` is cloneable; its clones share one
nonce-keyed publication map and profile snapshot. `new` creates the registry;
`register`/`register_at` add or return an owning `PublicationHandle` for an
identical publication;
`lookup`/`lookup_at` authorize an operator against a live nonce and return a
publication snapshot;
`retire` removes one nonce; `retire_expired`/`retire_expired_at` sweep expired
entries; `retire_all` clears the map; `replace_profile` installs a profile and
clears the map; and `active_len` reports the current map size. Registration
rejects a nonce collision with different rendezvous or grant content and
enforces the profile's active-publication cap. Re-registering the same
bootstrap and grant retains the original expiry. `PublicationHandle::retire`
or dropping its final owner removes the nonce from the registry. The register
and lookup paths perform lazy expiry sweeps; `active_len` does not sweep.

An incoming handle retains the listener profile, local credential/role, validated
peer chain, and SNI association. It is constructed by the configured listener
path. `PortalServerSession::accept` consumes this evidence after QUIC establishment;
its caller cannot substitute a raw connection lacking the required evidence.
Ephemeral signing capabilities belong to the individual attempt/connection;
the shared profile retains only provisioning-lifetime secrets.

The configured listener may serve several active publications. The first
request's nonce and authenticated client identity resolve the particular
publication. The global client-certificate verifier enforces the allowed
operator set; the publication check then enforces its exact operator/channel
grant. SNI selects the local service, and never supplies a claimed client identity.

## Certificate profile

The certification path is `tunnel leaf -> portal identity -> provisioned root`.
The root is local trust; the peer presents the leaf and its portal identity
certificate, in that order. Validation checks the signatures on both links
against that path and the authorized identity certificate's portal hash (its
SHA-256 digest).
The leaf's issuer name alone is insufficient to select an identity.

The portal identity has critical `basicConstraints CA=true, pathLen=0` and
critical key usage containing `keyCertSign`. The root permits that intermediate.
Identity certificate extended-key-usage constraints, when present, must permit
the authorized leaf purposes. Root and identity key material use P-256 and
the path signatures use ECDSA/SHA-256 in this profile. Minting can establish
this runtime root through an external provisioning ceremony.

Every leaf has a fresh P-256 public key, a positive random serial with at least
128 random bits and at most 20 encoded octets, critical `CA=false`, and critical
key usage `digitalSignature`. Its EKU is exactly `serverAuth` for the endpoint
or `clientAuth` for the operator. Its sole DNS SAN is respectively the selected
`server_name` or the provisioned operator name. All other standard path/name
constraints and critical extensions are validated. Unsupported critical
extensions fail verification.

Peers MUST validate both the certificate path and the expected portal identity
and role. A valid leaf from another portal under the same root is rejected.
The leaf signature is checked with the validated, authorized intermediate key;
TLS CertificateVerify and Finished establish live key possession and transcript
integrity. The root trust store is restricted to the provisioned root.

The client supplies its fresh leaf via configuration scoped to one connection
attempt. The accepting side resolves a fresh server credential for each new
handshake. A concurrent listener may use rustls `ResolvesServerCert` or
connection-specific server configuration; issued credentials must remain
associated with their handshake, without a mutable shared "last certificate."
An issuance failure aborts that handshake. A failed attempt retires its issued
key; a subsequent attempt issues a new one. A TLS handshake retry within the
same connection follows the TLS library's credential/transcript rules.

The server requires a client certificate. Both peers use full TLS handshakes:
client resumption storage, server session storage/tickets, and 0-RTT are
disabled. QUIC connection migration retains an existing authenticated connection
and its credentials. Reconnect creates a new connection and fresh credentials.

## Lifecycle policy

Provisioning supplies positive `leaf_lifetime_seconds`,
`max_peer_leaf_span_seconds`, `publication_lifetime_seconds`,
`handshake_budget_seconds`, and `max_connection_seconds`, and nonnegative
`clock_skew_seconds`. It also supplies positive caps for concurrent handshakes,
active publications, buffered discovery candidates, and pending verifications.
All are bounded integers validated against local implementation limits. Wire
limits below are fixed across deployments; these local limits may be stricter.

Let `now` be trusted local Unix seconds and `skew` the local configured bound.
Issuance sets:

```text
notBefore = max(identity.notBefore, root.notBefore, now - skew)
notAfter  = min(identity.notAfter, root.notAfter, now + leaf_lifetime_seconds)
```

Arithmetic is checked. Issuance requires `notBefore <= now < notAfter` and a
positive interval. For verification, let `lower` be the latest notBefore and
`upper` the earliest notAfter across the leaf, identity, and provisioned root.
Require `lower < upper`, `lower <= now + skew`, and `now - skew <= upper`.
Use `validation_time = clamp(now, lower, upper)` for the complete path,
treating the integer-second `upper` as an exclusive `notAfter` boundary when
checking each certificate's `notBefore <= validation_time < notAfter` validity.
This chooses a single locally justified time for the complete path; signature,
name, usage, and delegation checks retain their full requirements.
The received leaf's `notAfter - notBefore` must be positive and at most
`max_peer_leaf_span_seconds`. Deployments provision issuer spans and peer limits
consistently, including backdating. Unavailable/untrusted time fails closed.

At successful authentication a monotonic connection deadline is the earliest
of `max_connection_seconds` and `upper + skew - now` for both the local and
peer paths at that sampled local time. A zero or negative remaining duration
rejects authentication. Handshake processing has
its own monotonic budget. Recheck credential validity before releasing each
action; close on expiry, deadline, or clock failure. The client also performs
this live check after verifying the stage-4 acknowledgement and before
returning the established session. A lifecycle failure from action-proof
creation or request submission closes the client transport before returning
the typed error. The application time agreement is subject to these outer
limits.

Long-term configuration updates occur through authenticated local provisioning.
Installing a replacement snapshot closes sessions and retires publications
using the replaced snapshot. Removal of a peer grant takes effect through that
operation. Reconnect validates the new snapshot. A deployment's protected local
provisioning mechanism owns update authorization and rollback resistance.

The runtime owner tracks whether each snapshot is active or retired separately
from its immutable credentials. Replacement has an atomic retirement boundary:
publication registration, transition to application-ready, and action release
are serialized with that boundary. Each of those operations requires its
snapshot to be active at its own commit point. A retained `Arc` preserves memory
lifetime; authorization follows the runtime owner's active-snapshot state.
After retirement, pending handshakes are cancelled and established connections
are closed. An action released before retirement may already be executing;
application cancellation follows the action owner's policy.

On failure or close, the implementation drops connection-private signing and
exporter/MAC key references and clears mutable secret buffers where supported.
Issuance caches retain only long-term identity capabilities. Memory-erasure
claims require evidence about library-owned copies and allocator behavior.

## Canonical encoding

All cryptographic inputs below are octet strings. `||` is concatenation;
`U8`, `U16`, `U32`, and `U64` are fixed-width unsigned big-endian encodings.
`I64` is fixed-width signed two's-complement big-endian. `V(bytes)` is
`U32(length) || bytes`. `Text` is a `V` of its stated ASCII or UTF-8 encoding.
Literals are their exact ASCII bytes, with no terminator. Hashes and nonces
have fixed 32-byte widths. The schemas fix field order. Parsers consume the
whole input, reject trailing/truncated/oversized data and arithmetic overflow,
and enforce canonical representation before cryptographic or state acceptance.

Channel id and domain are nonempty UTF-8 byte strings of at most 255 bytes
each, compared byte-for-byte. Their length prefixes preserve field boundaries.
An action id is a nonempty UTF-8 value of at most 255 bytes, also satisfying
HTTP header-value constraints when sent. Binary values in HTTP headers use
exactly 64 lowercase hexadecimal characters for 32 bytes; proofs are compared
as fixed-length bytes using constant-time MAC verification.

`RendezvousBootstrap` has exactly this representation:

```text
"PRB2" || U8(address_family) || address_octets || U16(port)
       || Text(server_name) || session_nonce
```

`address_family` is 4 or 6 with respectively 4 or 16 network-order address
octets. The port is 1..65535. IPv6 uses scope id zero; IPv4-mapped IPv6 is
rejected to preserve one representation. The public address accessor formats
this typed socket address. The name follows the provisioning grammar. The
nonce is generated from 32 bytes of secure entropy for a new publication.
Retries of the same publication reuse its bootstrap verbatim. `B` denotes
these canonical bytes and `BH = SHA256(B)`.

Profile-v2 parsing accepts only these schemas and version literals. Other
versions and legacy certificate-bearing payloads produce
`UnsupportedVersion` or `InvalidMessage`. There is one v2 implementation path.

## Discovery packet

A discovery operation selects a provisioned channel and expected endpoint policy
before attempting packet decryption. The endpoint announces its own bootstrap
to the authorized operator's X25519 public key. The operator uses its own
X25519 private key and that endpoint's provisioned Ed25519 public key.

For one round on one Dropspot, define:

```text
D = Text("portal.discovery.context.v2") || Text(channel_domain)
    || Text(channel_id) || endpoint_identity_digest || operator_identity_digest
    || endpoint_ed25519_public_key || operator_x25519_public_key
M = U8(dropspot_endpoint_index) || U64(generation) || U64(round) || V(B)
S = Ed25519.Sign(endpoint_discovery_signing_key,
                 Text("portal.discovery.signature.v2") || V(D) || V(M))
P = V(M) || S || Z
|P| = L = DROPSPOT_PACKET_BYTES - 4 - 32 - 4 - 16 = 65480
Z = zero bytes filling the remainder of P
info = SHA256(Text("portal.discovery.hpke.v2") || V(D))
enc, ct = HPKE.SealBase(operator_x25519_public_key, info, empty_aad, P)
packet = "PDP2" || enc || V(ct)
```

Identity digests are SHA-256 of the exact provisioned identity certificate DER;
these digests are the [portal hashes](vocabulary.md#tunnel-identity) used by
the trust policy;
raw Ed25519 and X25519 public keys are each 32 bytes. `S` is 64 bytes and `enc`
is 32 bytes. Each packet uses a fresh single-shot HPKE context at sequence zero.
Retransmission may reuse the identical packet bytes; changed plaintext requires
a new HPKE encapsulation. The implementation uses an RFC 9180 library with KEM
input validation, including rejection of all-zero X25519 DH output.

This profile's maximum bootstrap is 312 bytes (IPv6 and a 253-byte name),
and maximum `M` is 333 bytes; these remain parse limits inside the fixed-size
packet. The sealed packet is exactly `DROPSPOT_PACKET_BYTES` (65536) bytes.
Reject a packet whose length is not 65536 before HPKE open. The receiver opens
HPKE, parses `P` and `M` exactly, requires every byte of `Z` to be zero, and
verifies the Ed25519 signature with strict canonical encoding and small-order-
key rejection.
It then checks the actual read endpoint equals the signed index in `0..15`,
validates `B`, and checks `server_name` equals the selected policy's name.
Only then may `(generation, round, B, authenticated peer policy)` enter quorum
selection. The peer-policy association stays with the resolved handoff through
connect. On the announcing side the handoff retains the intended operator grant.

Quorum grouping uses verified plaintext `B` and the channel/peer-policy context,
never ciphertext or signatures. This allows independently randomized packets
to agree on the same bootstrap across rounds. The existing Dropspot
contiguous-round and distinct-endpoint requirements apply within that context. Invalid
packets contribute no candidate and cannot advance committed state.

Generation/start-round ordering uses the Dropspot contract's selection rule over
buffered authenticated candidates. Numeric generation preference is scoped to
that rule. Deduplicate the same authenticated endpoint/generation/round/B tuple
while buffered; resource caps produce explicit local capacity failures.

### Publication and replay lifetime

Before dispatching, the endpoint registers an active local publication containing
`B`, its authorized operator/channel grant, and a monotonic expiry. The
registration survives provider-task dispatch and remains owned by the session
or an explicit publication owner. It is retired at expiry, owner close/drop, or
profile replacement; process restart begins with an empty active registry and
fresh publication nonces.

A nonce identifies one `B` and grant within a profile snapshot. Registration
rejects a collision with different content or grant. Re-dispatching the same
registration retains its original expiry. Both stage-1 admission and stage-3
confirmation require that registration to remain active. Publication retirement
closes pending negotiations using it; application-ready connections retain
their own credential/connection deadlines. Session close additionally closes
its active tunnel as specified by the session contract.

On the endpoint, the application-ready commit atomically checks the active
snapshot and publication registration, its monotonic expiry, and the connection
deadlines, then promotes that pending negotiation to a ready connection.
Publication retirement and this commit are serialized: retirement first rejects
the negotiation; readiness first makes it subject to the ready-connection
lifetime. The final acknowledgement must have been sent successfully before
this commit. The client applies its own active-snapshot and connection-deadline
checks when committing readiness after verifying that acknowledgement.

A discovery packet can be observed repeatedly while its publication is active.
Across separate resolves, the same valid bootstrap can be returned for reconnect.
The endpoint checks the first connection-bound request against its active
publication and expected operator. Replaying a retired announcement therefore
cannot authorize a tunnel. An uncontacted or suppressed route may still prevent
progress. This profile's discovery replay guarantee is active-publication
authorization, plus duplicate-resistant quorum evidence within each resolve.

## Exporter-bound authorization

Both peers finish mutual TLS and check the selected peer identity/grant before
computing Portal authorization. Define the following from that connection and
the locally retained or authenticated discovered bootstrap:

```text
C = Text("portal.tunnel.context.v2") || BH || Text(server_name) || session_nonce
    || Text(channel_domain) || Text(channel_id)
    || operator_identity_digest || endpoint_identity_digest
    || Text("operator") || Text("endpoint")
E = TLS-Exporter("EXPORTER-Portal-Authorization-v2", SHA256(C), 32)
Proof(stage, fields) = HMAC-SHA256(channel_key,
    Text("portal.tunnel.proof.v2") || E || SHA256(C)
    || U8(stage) || V(fields))
```

`TLS-Exporter` is the TLS 1.3 exporter in RFC 8446 section 7.5 with the exact
label bytes, the 32-byte context value, and 32-byte output length. With quinn,
these are passed directly to `Connection::export_keying_material`; exporter
failure aborts authorization. Digests come from the verified identity path,
matched to provisioning, and role order is always operator then endpoint.
The active endpoint registry supplies `B`; raw client input selects an entry
but does not replace it. Both peers use the received authenticated bootstrap
address, rather than a socket address observed after NAT or QUIC migration.

This retains the provisioned channel secret as a session-authorization factor
alongside mutual TLS. The exporter is local connection evidence and stays out
of protocol headers and diagnostics. Stage separation binds each proof to its
direction and phase:

| Stage | Sender and meaning | `fields` |
| --- | --- | --- |
| 1 | Operator time request | `I64(operator_sent_ms)` |
| 2 | Endpoint time response | `I64(operator_sent_ms) || I64(endpoint_received_ms) || I64(endpoint_sent_ms) || I64(lifetime_ms)` |
| 3 | Operator confirmation | The four exchange timestamps, ordered operator-sent, endpoint-received, endpoint-sent, operator-received, each `I64`, followed by `I64(chosen_lifetime_ms)` |
| 4 | Endpoint confirmation acknowledgement | The same four timestamps and chosen lifetime in the same order |
| 5 | Operator action | `Text(action_id) || U64(sequence) || I64(not_before_ms) || I64(expires_ms)` |

The stage identifies the operation and role. HTTP/3 integrity binds the complete
request/response, including method, path, and body, on the authenticated
connection. Stage-5 validation authorizes the action headers; application
semantics and execution multiplicity remain governed by the action contract.

## Opening exchange

The opening HTTP/3 requests use `/portal.v2.Portal/Time` and
`/portal.v2.Portal/Time/Confirm`. The request authority names the canonical
`server_name` used as TLS SNI. The first request carries:

- `portal-session-nonce`: the publication nonce in lowercase hex;
- `portal-bootstrap-digest`: `BH` in lowercase hex;
- `portal-session-proof`: stage-1 proof in lowercase hex;
- `portal-time-operator-sent-ms`: canonical signed decimal i64.

the server selects the active publication by nonce and authenticated operator
grant, checks the digest, request authority, method `POST`, exact path, and
proof, and retains the initial timestamp. Endpoint timestamps, the positive
remaining connection lifetime offer, and the stage-2 proof over all four fields
are returned in a `200 OK` response using the tunnel contract's time headers.

The operator verifies stage 2 using its stored initial timestamp, samples the
receive time, takes the minimum of its own remaining connection lifetime and the
endpoint offer, and sends a POST confirmation with the four timestamps, the
chosen lifetime, and stage-3 proof. The server requires all three previously
known timestamps to match exactly, requires `0 < chosen_lifetime_ms <=
offered_lifetime_ms`, checks stage 3, computes the same agreement, and returns
`200 OK` with the chosen lifetime and stage-4 proof. The client checks stage 4
before connect returns. The server exposes its session only after confirmation
is validated and its acknowledgement is sent successfully. Peer receipt of an
acknowledgement is an asynchronous delivery event; the client remains gated
until it verifies it.

Each recognized security header occurs exactly once. Decimal integers use the
shortest base-10 representation, with a minus sign only for negative i64 values.
Negotiation bodies are empty and requests finish their send side. Query strings,
unexpected negotiation requests, and out-of-order requests fail the opening
exchange. A connection binds one bootstrap and one grant. Subsequent action
requests carry stage-5 proofs and the existing action-validity headers.

The receiver processes the time requests in order and exposes no application
request before the exchange completes. Speculative arrival is rejected while
the confirmation gate is closed; the server applies the confirmation request
shape to that next stream, and it cannot bypass the gate. A negotiation failure
closes the connection with QUIC application code `0x100` and reason
`tunnel negotiation failed`, retires its private resources, and returns a typed
local error.

## Error and state contract

Useful local failure categories are `InvalidTrustProfile`, `ClockUnavailable`,
`UnsupportedVersion`, `InvalidMessage`, `DiscoveryAuthenticationFailed`,
`PeerNotAuthorized`, `CredentialInvalid`, `PublicationInactive`,
`ChannelBindingFailed`, `InvalidNegotiation`, `CapacityExceeded`, and
`DeadlineExceeded`. These describe semantics rather than frozen Rust enum names.
Errors and telemetry redact secrets, decrypted bootstrap bodies, and proofs.

The security state machine is:

```text
Provisioned -> DiscoveryAuthenticated -> PeerTlsAuthenticated
            -> OperatorAuthorized -> EndpointAuthorized
            -> ConfirmationValidated -> ApplicationReady -> Closed
```

The accepting side uses its registered publication in place of received
discovery. Each peer records only transitions justified by its received and
verified evidence; the two views progress asynchronously. Discovery handoffs,
verified TLS peers, and application-ready sessions should be distinct types or
private construction boundaries. Arbitrary caller-supplied `quinn::Connection`
values require the same verification evidence before entering this machine.

Pending states time out under the handshake budget and release resources.
Admission control occurs before expensive issuance or decryption where possible;
all successful transitions are independent of logging success. Capacity failure
preserves existing authenticated state and produces an explicit local result.

## Conformance and proof

Implementations must produce deterministic test vectors for `B`, `D`, `M`,
signature input, HPKE `info`, `C`, and each proof stage. Cryptographic vectors
use fixed test-only key material and HPKE ephemeral randomness. First verify
the HPKE implementation against RFC 9180 Appendix A.2 and Ed25519 against
RFC 8032 vectors, then verify Portal framing/composition with independent
encoding calculations. Production entropy remains supplied by the system.

### Framing and MAC fixture

Use address `127.0.0.1:4545`, name `endpoint.test`, nonce `44` repeated 32
times, domain `portal.test`, and channel id `audit`. The channel key is `11`
repeated 32 times, operator identity digest is `22` repeated 32 times, and
endpoint identity digest is `33` repeated 32 times. Inject exporter bytes `55`
repeated 32 times into the pure proof function and use operator-sent time 1000.
These synthetic digests/exporter values isolate encoding and MAC evaluation;
real-handshake tests obtain them from validated certificates and the exporter.

```text
B.length = 60
B.hex = 50524232047f00000111c10000000d656e64706f696e742e746573744444444444444444444444444444444444444444444444444444444444444444
SHA256(B) = 8a19cf8867afb89ce3ead5e2560d23a6137126e1da2c44ebf669f06e238f40b3
C.length = 221
SHA256(C) = eb79cbda90250bc1d55567b0c51311907183b9cf01bbc8f41c35bb2b2b02c5d4
stage1.fields.hex = 00000000000003e8
stage1.proof.hex = a5bb67e6fbe2b3a94ab1dac03a4bbd43b8fe9929d8d6fe2530a3027a5b0c48d7
```

### Discovery fixture

The PDP2 fixture uses channel id `audit`, domain `portal.test`, endpoint and
operator identity digests `33` and `22` repeated 32 times, endpoint discovery
signing bytes `66` repeated 32 times, operator X25519 public bytes `77`
repeated 32 times, endpoint index 3, generation 7, round 11, and the PRB2
bootstrap from the framing fixture. The implementation uses RustCrypto
`hpke` version `0.12.0`: its public Base-mode setup API is exercised against
RFC 9180 Appendix A.2, with DHKEM(X25519, HKDF-SHA256), HKDF-SHA256, and
ChaCha20Poly1305 matching this profile.

```text
D.length = 183
D.hex = 0000001b706f7274616c2e646973636f766572792e636f6e746578742e76320000000b706f7274616c2e746573740000000561756469743333333333333333333333333333333333333333333333333333333333333333222222222222222222222222222222222222222222222222222222222222222266666666666666666666666666666666666666666666666666666666666666667777777777777777777777777777777777777777777777777777777777777777
M.length = 81
M.hex = 030000000000000007000000000000000b0000003c50524232047f00000111c10000000d656e64706f696e742e746573744444444444444444444444444444444444444444444444444444444444444444
signature_input.length = 305
signature_input.hex = 0000001d706f7274616c2e646973636f766572792e7369676e61747572652e7632000000b70000001b706f7274616c2e646973636f766572792e636f6e746578742e76320000000b706f7274616c2e74657374000000056175646974333333333333333333333333333333333333333333333333333333333333333322222222222222222222222222222222222222222222222222222222222222226666666666666666666666666666666666666666666666666666666666666666777777777777777777777777777777777777777777777777777777777777777700000051030000000000000007000000000000000b0000003c50524232047f00000111c10000000d656e64706f696e742e746573744444444444444444444444444444444444444444444444444444444444444444
info.hex = 898cd8fba8f2a266b99fa55c9137a468cc3af9e88bbfbb5489a1c78a64f17f56
packet.length = 65536
plaintext.length = 65480
plaintext.padding = zero bytes after V(M) || S, authenticated inside HPKE
```

### Acceptance matrix

| Case | Required result | Trust obligation |
| --- | --- | --- |
| Authority services denied; Dropspot and direct peer reachable | Full discovery, time exchange, and action round trip succeed; verification makes zero authority-service requests | T1 |
| Valid chain from another portal under the same root | Reject exact identity/role mismatch | T2, T4 |
| Tampered route/name/nonce/round/endpoint, wrong recipient, or forged sender | No authenticated discovery candidate | T3, T7 |
| Same valid bootstrap with randomized HPKE across endpoints | Matching plaintext quorum can complete; duplicate tuples add no evidence | T3 |
| Copied announcement after publisher retirement/restart | No application-ready tunnel | T3, T4 |
| Two sequential and two concurrent connections on one listener | Distinct client and server leaf public keys; valid role-specific chains | T5 |
| Missing client leaf, wrong EKU, invalid delegation/path, or credential outside the skew-bounded validity interval | Reject before application release | T2, T4 |
| Valid mutual TLS with wrong channel key or unauthorized publication grant | Opening exchange fails | T2, T4 |
| Publication expires between stages 1 and 3, or nonce registration conflicts | No application-ready tunnel from the failed negotiation | T3, T4 |
| Snapshot retirement races with readiness or action release | Operations committed after retirement fail, including when an old profile `Arc` remains live | T2, T6, T8 |
| Publication retirement races with the endpoint readiness commit | Retirement first rejects; readiness first preserves the established connection's separate deadline | T3, T4 |
| Proof copied to another QUIC connection or opposite direction | MAC validation fails | T4 |
| Changed initial timestamp in confirmation, duplicate header, wrong method/path/order, or wrong final proof | Opening exchange fails; zero released actions | T4, T6 |
| Same connection, same binding inputs at both peers | Equal exporter and stage proof bytes | T4 |
| Exporter context changes name, nonce, grant, identity, or bootstrap | Prior proof fails | T4 |
| Old wire version, certificate-bearing payload, trailing bytes, oversized length | Typed parse/version failure | T7, T8 |
| Untrusted clock, profile replacement, credential deadline, entropy failure, or resource cap | Explicit failure/close with gated application state | T5, T8 |

For formal modeling, authentication correspondence is conditional on the
specified keys remaining uncompromised. Bind a release event to its local
policy snapshot, ordered identities, `BH`, TLS connection, completed exchange,
and action validity. A peer compromise changes the corresponding assumptions;
CA signatures alone cannot prove application intent. Discovery confidentiality
assumes the recipient's long-term decryption key remains secret over the
observation period. TLS forward-secrecy claims depend on its ephemeral exchange
and erasure properties separately.

VALE verification must select the tool/version and code target, name imported
primitive and TLS guarantees, and prove the exact encoding/state predicates
mapped to T1-T8. Conformance vectors, adversarial integration tests, primitive
proofs, and end-to-end protocol proofs are separately recorded artifacts.

## References

- [RFC 5280](https://www.rfc-editor.org/rfc/rfc5280): X.509 path validation.
- [RFC 8446](https://www.rfc-editor.org/rfc/rfc8446): TLS 1.3 and exporters.
- [RFC 9001](https://www.rfc-editor.org/rfc/rfc9001): TLS use in QUIC.
- [RFC 9180](https://www.rfc-editor.org/rfc/rfc9180): HPKE, especially sections
  6, 7, 8, and 9 and Appendix A.2.
- [RFC 8032](https://www.rfc-editor.org/rfc/rfc8032): Ed25519.