# Implementation roadmap

The order is intentional: prove the security and transport shape on desktops before adding boot and hardware constraints.

## Phase 0: protocol and library gate

Deliver:

- a Rust workspace with versioned protocol types and a checked-in lockfile;
- wake-envelope test vectors covering valid, stale, replayed, malformed, and wrong-key frames;
- a recorded evaluation of QUIC and gRPC/HTTP/3 library compatibility on desktop and `x86_64-unknown-linux-musl`;
- an explicit first wake profile, including valid-frame count, time window, gap, replay window, and resource budgets.

Accept when the library choice can provide real gRPC semantics over QUIC or the incompatibility is recorded as a blocking design gap.

## Phase 1: desktop to desktop

Deliver two Rust desktop processes: an operator client and a dormant endpoint. They communicate over a real point-to-point network path and share only the configured test credentials.

Accept when:

- the endpoint emits no response before the valid-frame streak completes;
- a single valid frame never activates it;
- invalid, replayed, stale, reordered, and interrupted traffic cannot complete the streak;
- a completed streak enables an authenticated QUIC session;
- `Ping`, `GetStatus`, and `GetCapabilities` work as gRPC calls over that session;
- deadlines, cancellation, close, and session expiry return the endpoint to `Dormant`;
- packet captures, logs without secrets, and deterministic tests are retained as evidence.

## Phase 2: read-only troubleshooting

Add bounded diagnostics as an explicit capability. Stream a small, typed report rather than exposing an unrestricted shell. Define target identity, artifact version, resource limits, session expiry, and audit records.

Accept when a disconnected or expired operator cannot continue a diagnostic stream and no diagnostic request can mutate target state.

## Phase 3: musl runtime

Cross-compile the agent and its minimal dependencies for `x86_64-unknown-linux-musl`. Run it in a minimal VM or initramfs harness with controlled network setup and entropy. Record the artifact manifest, dependency audit, and measured dormant resource budget.

Accept when the same protocol tests pass against the musl binary and the process has no undeclared glibc or host-filesystem dependency.

## Phase 4: GRUB-bootable endpoint

Package a signed rescue kernel, initramfs, GRUB configuration, agent, and manifest. Bring up networking after kernel boot, then start the same dormant agent state machine. Test fallback boot, visible identity, diagnostic storage, and clean return to dormant state.

Accept when a physical or faithfully emulated target can boot the artifact, receive the desktop wake proof, expose the read-only gRPC diagnostics, and preserve the pre-activation silence property.

## Phase 5: hardening and controlled mutation

Only after the previous phases are evidenced, decide PSK provisioning and rotation, endpoint/operator identity, Secure Boot integration, recovery paths, reversible repairs, and explicitly confirmed mutating operations.

Accept when the threat model is updated with measured limits, key recovery is operationally documented, and every new capability has authorization, audit, size, timeout, and failure semantics.

## Explicit non-goals for the first repository

- public relay or broker infrastructure;
- automatic Internet exposure or discovery;
- a general VPN or unrestricted remote shell;
- unattended disk mutation or reboot;
- treating the archived Void USB scripts as the rescue protocol implementation;
- claiming that a PSK-authenticated AEAD tag is a public-key signature.