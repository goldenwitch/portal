# Security specification

## Assets

The design protects:

- the fact that a machine is running a rescue endpoint;
- the PSK and any derived wake or session keys;
- endpoint identity and operator identity;
- diagnostic data, disk contents, and repair capability;
- boot-artifact integrity and provenance;
- availability of the endpoint and its limited rescue resources.

## Threat model

Assume an unauthenticated network observer or sender can inject, replay, reorder, delay, and drop UDP packets. The attacker may scan the address, send malformed datagrams, and attempt to infer endpoint state from timing or responses. The attacker does not know the PSK in the base model.

The design does not claim to survive a compromised endpoint, a disclosed PSK, firmware-level compromise, or an attacker with physical control of an unverified boot medium. Those cases require separate recovery and boot-trust decisions.

## Required properties

1. **Silence before proof.** Dormant and candidate states send no response and expose no protocol-specific error.
2. **Work bounded before proof.** Packet length, source, rate, allocation, decryption, and streak work are all bounded independently of attacker-controlled input.
3. **Replay resistance.** Sequence, epoch, nonce, and freshness rules prevent a captured valid wake frame from advancing a later proof by itself.
4. **No wake oracle.** Invalid frames, stale frames, and almost-valid frames are indistinguishable at the network boundary within the permitted timing budget.
5. **Separated authorization.** Wake possession is not unrestricted command authorization. Every gRPC method has an explicit capability and deadline.
6. **Secret hygiene.** PSKs and derived material never appear in arguments, ordinary logs, diagnostics bundles, crash reports, or committed fixtures.
7. **Artifact integrity.** The bootable kernel, initramfs, GRUB configuration, and manifest have a documented signing and verification path.
8. **Fail closed.** Session expiry, failed authorization, malformed requests, resource exhaustion, and transport errors return to a non-mutating state.

## Abuse controls

The implementation must measure and test:

- maximum packets per second and bytes per second accepted while dormant;
- cryptographic work per source and globally;
- memory and file-descriptor ceilings before activation;
- maximum wake streak storage and expiry behavior;
- maximum gRPC message, stream, and diagnostic bundle sizes;
- session and idle deadlines;
- behavior under loss, duplication, reordering, and deliberate invalid-frame floods.

No production threshold is specified until the desktop proof supplies measurements for representative hardware and network conditions. The chosen thresholds must be versioned with the protocol profile.

## Security evidence

Before the boot milestone is complete, retain evidence for:

- deterministic wake-frame and replay test vectors;
- packet-capture proof of silence before activation;
- fuzz or property tests for envelope parsing and streak logic;
- dependency and cryptographic algorithm review for the chosen Rust stack;
- musl artifact dependency and reproducibility checks;
- signed boot-artifact verification on the target path;
- an operator-visible audit trail for every mutating capability, if mutation is later added.