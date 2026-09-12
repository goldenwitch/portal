# Protocol specification

This document owns the wire-level and state-machine behavior. It does not choose a particular Rust crate until the desktop proof has demonstrated the required QUIC and gRPC behavior.

## Roles and states

The rescue endpoint has four externally relevant states:

| State | Network behavior | Transition |
| --- | --- | --- |
| `Dormant` | Receives bounded UDP datagrams, performs cheap structural filtering, and sends nothing. | A frame passes structural checks and is eligible for authenticated decryption. |
| `Candidate` | Decrypts only frames allowed by the rate and size budget. It still sends nothing. | A valid frame streak is completed, or the candidate window expires. |
| `Activated` | Creates the active QUIC listener/session path. | The authenticated wake proof is complete. |
| `Session` | Serves the authorized gRPC API over the authenticated QUIC connection. | Session expiry, explicit close, transport failure, or endpoint shutdown returns to `Dormant`. |

The endpoint MUST NOT emit a negative acknowledgment, timing-specific error, retry token, or QUIC response while it is `Dormant` or `Candidate`.

## Wake envelope

The exact binary encoding is a versioned implementation artifact, but every wake frame MUST carry these logical fields:

```text
protocol_version
key_id
epoch
sequence
nonce
encrypted_wake_record
authentication_tag
```

The encrypted record MUST include enough information to establish all of the following:

- the intended protocol version and endpoint scope;
- a fresh operator challenge or session nonce;
- an expiration or freshness bound;
- the requested wake profile;
- an encrypted operator identity or key reference when the deployment has one.

The PSK is never placed on the wire. `key_id` may identify a configured key slot, but it must not disclose the key. An AEAD algorithm with explicit nonce and key-derivation rules is required; the first candidate should be ChaCha20-Poly1305, subject to the musl and library compatibility gate.

## Continual decryption gate

"Continual decryption" means more than one packet decrypting successfully. A deployment profile MUST define:

- `valid_frame_count`: the number of valid frames required;
- `activation_window`: the maximum elapsed time for the streak;
- `max_interframe_gap`: the maximum permitted gap between valid frames;
- `replay_window`: the accepted sequence range and epoch behavior;
- a bounded CPU, memory, and packet budget while dormant.

The initial desktop experiment may use an explicitly labeled test profile such as eight valid frames within ten seconds. That is a measurement fixture, not a protocol decision, until packet loss, replay, CPU cost, and accidental activation have been tested.

For each candidate frame, the endpoint MUST:

1. Reject impossible lengths, versions, key identifiers, epochs, and nonces before decryption.
2. Apply a per-source and global rate budget before doing expensive cryptographic work.
3. Reject replayed, stale, or out-of-window sequence values.
4. Authenticate and decrypt using a key derived from the configured PSK, protocol version, key identifier, and epoch.
5. Validate the decrypted record schema, freshness, endpoint scope, and requested profile.
6. Advance the streak only for a fully valid record.
7. Reset or decay the streak after an invalid frame, an excessive gap, a window expiry, or a proof mismatch according to the selected profile.

The endpoint MUST NOT expose which of these checks failed. It MUST use bounded work and discard malformed input without allocating according to attacker-controlled lengths.

## Session establishment

After the wake proof completes, the endpoint may accept the active QUIC path. The active session MUST have its own authorization boundary:

- the wake proof establishes permission to attempt a session;
- QUIC TLS 1.3 authenticates the transport according to the deployment identity model;
- the gRPC service authorizes each operation and capability;
- session expiry and explicit close erase ephemeral session state and return the endpoint to `Dormant`.

The wake PSK MUST NOT be treated as a blanket command authorization token. A deployment may derive separate wake and session keys from a root secret, or use a device/operator identity for the active session.

## QUIC and gRPC requirement

The first desktop proof MUST demonstrate all of the following over the same active QUIC connection:

- a standards-compatible QUIC handshake with no TCP fallback;
- gRPC framing and status behavior, not only protobuf messages on custom streams;
- cancellation and deadline propagation;
- bounded message and stream sizes;
- clean session close and re-entry to the dormant state.

The Rust library choice is a compatibility gate. If the selected gRPC library only supports HTTP/2 over TCP, the implementation must stop and record the incompatibility rather than silently replacing QUIC or calling a custom stream protocol gRPC.

## Initial gRPC surface

The desktop-to-desktop proof should expose only:

- `GetStatus`: protocol version, endpoint state, boot identity, and session expiry;
- `GetCapabilities`: read-only diagnostics and transport capabilities;
- `Ping`: an authenticated round-trip used by integration tests.

The next diagnostic slice may add a bounded `StreamDiagnostics` operation. Arbitrary shell execution, unrestricted file writes, and reboot commands are not part of the initial service contract.