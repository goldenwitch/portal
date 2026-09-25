# Portal Specifications

This index is the entry point for the Portal contracts and canonical vocabulary.
Numeric values stated in the contracts, such as sizes, deadlines, and
uncertainties, are those of the reference community's manifest; every fixed
value comes from a community's manifest.

## Vocabulary

- [Portal vocabulary](vocabulary.md) defines the Portal, pitcher, catcher,
  Dropspot, community, slot, pitch, and round objects together with lifecycle
  handoffs and trust terms.

## Contracts

- [Trust contract](trust.md) defines mint-time provisioning, runtime trust
  independence, hostile discovery, tunnel credentials, and proof obligations.
- [Authentication profile v2](authentication.md) defines algorithms, credential
  policy, discovery wire encoding, mutual TLS, connection-bound proofs, and
  the conformance matrix implementing the trust contract.
- [Portal contract](portal.md) defines the public API, lifecycle, rendezvous,
  channel, and contiguous-run behavior.
- [Dropspot contract](dropspot.md) defines Dropspot storage, community
  parameters, HTTP/3 transport, and pitcher and catcher behavior.
- [Tunnel contract](tunnel.md) defines direct contact, QUIC/HTTP/3
  negotiation, time agreement, authenticated actions, and streams.

## Proposals

The contracts adopt these proposals; their open items are the pending
decisions the contracts name.

- [Dropspot core specification](../proposals/Dropspot%20core%20specification.md)
- [Dropspot binding proposal](../proposals/Dropspot%20binding%20proposal.md)
- [Portal knock proposal](../proposals/Portal%20knock%20proposal.md)
- [Community manifest proposal](../proposals/Community%20manifest%20proposal.md)
- [Engineering opens](../engineering-opens.vine) tracks the engineering
  questions raised while adopting them.

## Remediation

- [Remediation plan](../remediation.vine) records audit evidence, decisions,
  ownership, and acceptance criteria.
- [Dropspot community remediation](../dropspot-community-remediation.vine) records
  the follow-on process and community work.
