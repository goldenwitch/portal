# Security skeleton

This document records the security boundaries while the cryptographic construction takes shape.

## Trust separation

- The wake board may be observed or accessed anonymously.
- Board content encryption makes a wake meaningful to its intended participants while board access remains anonymous.
- Wake recognition advances rendezvous; tunnel authorization grants session access.
- The tunnel carries its own identity and authorization boundary.
- Boot-artifact integrity forms a trust boundary alongside network access.

## Threats to keep visible

The design must account for board observers and posters, replay, traffic injection, loss, delay, malformed content, endpoint scanning, disclosed wake material, compromised boot media, and a broken or hostile board service.

The wake construction is an open choice among a PSK, a signature, or both. The board may express movement alone or carry a one-time rendezvous capability.

## Security questions before the wire specification

- What proves that a board change is relevant to one endpoint?
- What does an observer learn from board movement?
- What is the relationship between wake material and tunnel credentials?
- What happens when wake material is copied, replayed, rotated, or revoked?
- How much work may an endpoint perform while watching the board?
- What does the endpoint reveal before the tunnel is authorized?
- How are boot artifacts and future repair actions trusted?

These questions should be answered before fixing fields, algorithms, timing thresholds, or diagnostic capabilities.