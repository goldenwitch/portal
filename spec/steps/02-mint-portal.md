# Step 2: Mint a portal

A portal is minted with everything it needs to verify discovery, tunnels, and
actions locally, without reaching any authority at runtime.

## Who

Whoever provisions the portal, and the portal that receives the profile.

Portal minting MUST take the complete minted community manifest from
[step 1](01-mint-community.md) as input. The portal minter chooses Local values
within the manifest's bounds; Community and Protocol values come from the
manifest and are not overridden per Portal. It MUST verify
`manifest.community_hash` with the same canonical identity algorithm used by
community minting before generating Portal credentials, and rejects a missing,
unsupported, or mismatched identity.

## Settings

| Setting | Scope | Used for |
| --- | --- | --- |
| Certificate algorithms (X.509 v3, P-256, ECDSA with SHA-256) | Protocol | Root and identity certificates |
| Discovery keys (X25519, Ed25519) | Protocol | Pitch encryption and signing keys |
| Canonical name limits (253-byte name, 63-byte label) | Protocol | Local and peer names |
| Channel id and domain limit (255 bytes) and 32-byte channel secret | Protocol | Channel grants |
| Lifecycle parameters and resource caps | Local | Supplied here within the manifest's bounds; used from [step 4](04-publish.md) on |

## Requirements

### Algorithms and keys

| Purpose | Construction |
| --- | --- |
| Identity and tunnel certificates | X.509 v3, P-256 keys, ECDSA with SHA-256 |
| Direct transport | QUIC with TLS 1.3, ALPN `h3`, mutual certificate authentication |
| TLS key exchange | X25519 or secp256r1 ephemeral key exchange |
| TLS cipher suites | TLS_AES_128_GCM_SHA256 or TLS_CHACHA20_POLY1305_SHA256 |
| Pitch encryption | RFC 9180 HPKE Base mode: DHKEM(X25519, HKDF-SHA256) `0x0020`, HKDF-SHA256 `0x0001`, ChaCha20Poly1305 `0x0003`; `U(enc)` carries the encapsulated key as required by [step 5](05-seal-pitches.md) |
| Pitch authentication | RFC 8032 Ed25519 signatures, using a dedicated keypair |
| Tunnel authorization | HMAC-SHA256 keyed by the provisioned channel key, bound to a TLS exporter |
| Digests | SHA-256 |

Each portal owns separate identity-signing, discovery-decryption, and
discovery-signing keys.

The exact uniform encoding `U(enc)` is still open; see [step 5](05-seal-pitches.md).

### Provisioning bundle

| Component | Contents and purpose |
| --- | --- |
| Own identity | Identity certificate, its portal hash, and private signing capability |
| Issuance authority | Permission for that identity to issue tunnel certificates |
| Peer trust | Public trust anchors and the identities and roles authorized under them by portal hash |
| Discovery credentials | Own private decryption capability, peers' public encryption keys, and the material needed to authenticate pitchers |
| Verification policy | Algorithms, delegation constraints, peer selection, validity, clock, and lifecycle rules |

Portals minted under a common authority share a public trust anchor. Each
portal retains its own private credentials.

### `PortalTrustProfile`

`PortalTrustProfile` is an immutable, validated local configuration minted
against the required community manifest. It retains the verified community
version and 32-byte identity hash. Its logical fields are:

- one root trust anchor and the local CA-capable portal identity certificate
  with its matching private signing capability;
- the local canonical name, X25519 discovery private key, and Ed25519 discovery
  signing key, with the corresponding public keys checked on construction;
- pitcher policy records indexed by canonical `server_name`, each holding the
  pitcher's portal hash, its X25519 encryption and Ed25519 verification keys,
  and its permitted grants;
- catcher policy records mapping each permitted catcher's portal hash to its
  canonical name, discovery public keys, and permitted grants;
- channel grants, each holding an id, a domain, a 32-byte secret, and the
  ordered catcher/pitcher identity pair it authorizes. The pair names which
  portal pitches in the grant's rendezvous;
- the lifecycle parameters and resource caps listed below, and a local clock
  interface that can report an unavailable or untrusted time sample.

The portal hash is the SHA-256 digest of the exact provisioned identity
certificate DER. Policy selects peers by portal hash. A portal may hold
records for both roles, and each selected grant and role resolves to one
expected identity and key mapping.

### Canonical names

A canonical name is an ASCII lowercase DNS name of 1..253 bytes, with labels of
1..63 letters, digits, or hyphens that start and end with a letter or digit.
The final label contains a letter. Provisioning rejects wildcard,
trailing-dot, IP-literal, and noncanonical forms. Names are local identity
selectors and are never resolved. `server_name` is the sole identity selector a
bootstrap carries.

### Identity certificate

The portal identity certificate has critical `basicConstraints CA=true,
pathLen=0` and critical key usage containing `keyCertSign`, and is signed by
the provisioned root. Identity extended-key-usage constraints, when present,
permit the leaf purposes. Minting can establish the root through an external
provisioning ceremony.

### Lifecycle parameters

Provisioning supplies positive `leaf_lifetime_seconds`,
`max_peer_leaf_span_seconds`, `publication_lifetime_seconds`,
`handshake_budget_seconds`, and `max_connection_seconds`, a nonnegative
`clock_skew_seconds`, and positive caps for concurrent handshakes, active
publications, and pending verifications. All
are bounded integers validated against local limits.

### Validation

Provisioning validates key/certificate matches, chain and delegation
constraints, unique mappings, the matching root, and every parameter.
Ambiguous mappings or unsupported cryptography produce `InvalidTrustProfile`
before any network activity. Secret-bearing objects redact their diagnostics
and expose signing, decryption, or MAC capabilities only to consumers with the
necessary scope.

## Hands on

One `Arc<PortalTrustProfile>`, shared unchanged by the session, discovery, and
TLS configuration in every later step. Discovery pitches and tunnel exporter
contexts bind the verified community hash; profiles from different manifest
contents therefore cannot interoperate as the same community.

## Source

This profile defines the preshared trust used by discovery and direct contact.
