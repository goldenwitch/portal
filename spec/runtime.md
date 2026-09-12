# Runtime and boot specification

This document owns the executable shape of the rescue tunnel and the boundary between the desktop proof and the eventual bootable endpoint.

## Components

The future Rust repository should keep these responsibilities distinct:

- `rescue-proto`: versioned protocol types, generated gRPC types, cryptographic test vectors, and shared validation rules;
- `rescue-agent`: endpoint state machine, wake listener, QUIC server, and gRPC authorization;
- `rescue-client`: operator desktop application and explicit session controls;
- `rescue-boot`: kernel, initramfs, GRUB configuration, signing metadata, and target packaging;
- `rescue-test`: deterministic protocol, replay, loss, malformed-input, and integration tests.

The desktop proof may combine binaries temporarily, but it MUST preserve these ownership boundaries in the code and protocol types.

## Desktop-first proof

Both endpoints in the first proof run as ordinary Rust desktop processes. They use the same protocol implementation and PSK test fixture, but each process must have a distinct role, configuration, and identity. The proof runs over a real point-to-point network path as well as loopback so that packet loss, reordering, and firewall behavior are observable.

The desktop client MUST:

- load secrets from a protected configuration mechanism or interactive input, never from a command-line argument or ordinary log;
- display the target identity, active capabilities, session expiry, and action authorization before a diagnostic operation;
- redact PSKs, derived keys, nonces, and decrypted wake records from logs;
- make session close and return to dormant state explicit.

The desktop endpoint MUST expose the same dormant behavior required on the booted target. A desktop shortcut that starts the QUIC server immediately is not an acceptable substitute for the wake proof.

## musl target

The primary target is `x86_64-unknown-linux-musl`.

The target build MUST:

- pass a clean musl link and dependency audit without glibc-only runtime assumptions;
- make static versus dynamic dependencies explicit in the release artifact;
- avoid filesystem, locale, DNS, time, and entropy assumptions unavailable in a minimal initramfs;
- keep pre-activation memory, thread, file-descriptor, and packet budgets bounded;
- produce a reproducible artifact manifest including source revision, Rust toolchain, target, dependency lockfile, and hash.

The first musl milestone may run the agent in a minimal VM or equivalent harness. A successful musl build alone is not proof that the GRUB boot path or target networking works.

## GRUB and rescue boot

GRUB is responsible for selecting and loading a signed rescue kernel, initramfs, and configuration. The rescue agent starts after the kernel has initialized userspace and networking. The design MUST NOT imply that GRUB itself carries the QUIC or gRPC implementation.

The rescue image SHOULD default to:

- no persistent writes except an explicitly mounted diagnostic destination;
- no listening service other than the bounded dormant wake listener;
- no automatic mutating repair action;
- a visible boot identity and artifact version for the operator;
- a deterministic return to the dormant state after session expiry.

The boot milestone must define how the target obtains network configuration, how the operator discovers the endpoint without a public relay, and how signed artifacts are checked. UEFI Secure Boot support is a required security decision before calling the image production-ready; it is not assumed merely because GRUB boots.

## Diagnostic privilege boundary

The rescue environment may need privileged access to inspect disks, logs, boot records, and hardware. That privilege is local to the endpoint process and does not automatically grant the operator every action. Operations should be divided into:

- read-only inspection;
- reversible repair preparation;
- explicitly confirmed mutation;
- reboot or power control.

Each operation requires a declared capability, an authorization check, bounded input, an audit record, and a failure path that leaves the endpoint recoverable. The first implementation stops at read-only inspection.