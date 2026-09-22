# Portal Specifications

This index is the entry point for the Portal contracts and canonical vocabulary.

## Vocabulary

- [Portal vocabulary](vocabulary.md) defines the Portal, Dropspot, endpoint, and
  slot objects together with lifecycle handoffs and trust terms.

## Contracts

- [Trust contract](trust.md) defines mint-time provisioning, runtime trust
  independence, hostile discovery, tunnel credentials, and proof obligations.
- [Authentication profile v2](authentication.md) defines algorithms, credential
  policy, discovery wire encoding, mutual TLS, connection-bound proofs, and
  the conformance matrix implementing the trust contract.
- [Portal contract](portal.md) defines the public API, lifecycle, rendezvous,
  channel, and continuous decryption behavior.
- [Dropspot contract](dropspot.md) defines opaque Dropspot storage, HTTP transport, and
  rendezvous quorum behavior.
- [Tunnel contract](tunnel.md) defines QUIC/HTTP/3 negotiation, time
  agreement, authenticated actions, and streams.

## Remediation

- [Remediation plan](../remediation.vine) records audit evidence, decisions,
  ownership, and acceptance criteria.
- [Dropspot community remediation](../dropspot-community-remediation.vine) records
  the follow-on process and community work.
