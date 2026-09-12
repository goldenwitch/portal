# Security skeleton

This document records the security boundaries without choosing the cryptographic construction yet.

## Trust separation

- The wake board may be observed or accessed anonymously.
- Board content is encrypted; anonymous access must not make the wake meaningful to every observer.
- Recognizing a wake is not the same as authorizing the rescue tunnel.
- The tunnel has its own identity and authorization boundary.
- Boot-artifact integrity is a separate trust boundary from network access.

## Threats to keep visible

The design must account for board observers and posters, replay, traffic injection, loss, delay, malformed content, endpoint scanning, disclosed wake material, compromised boot media, and a broken or hostile board service.

The draft does not yet decide whether the wake uses a PSK, a signature, or both. It also does not decide whether the board is merely a movement signal or carries a one-time rendezvous capability.

## Security questions before the wire specification

- What proves that a board change is relevant to one endpoint?
- What does an observer learn from board movement?
- What is the relationship between wake material and tunnel credentials?
- What happens when wake material is copied, replayed, rotated, or revoked?
- How much work may an endpoint perform while watching the board?
- What does the endpoint reveal before the tunnel is authorized?
- How are boot artifacts and future repair actions trusted?

These questions should be answered before fixing fields, algorithms, timing thresholds, or diagnostic capabilities.