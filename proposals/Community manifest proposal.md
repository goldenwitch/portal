# Community manifest proposal

2026-09-22

## Scope and status

This proposal moves every fixed value Portal depends on out of code and into a versioned manifest. It covers the community parameters of the [Dropspot core specification](Dropspot%20core%20specification.md), the lifetimes of the [Portal knock proposal](Portal%20knock%20proposal.md), and every other number, size, label and identifier the implementation currently fixes as a constant.

It does not choose any value. The inventory below records what the code uses today so that nothing is missed.

The words MUST, MUST NOT, SHOULD and MAY are used as in RFC 2119. Open items carry no normative weight.

## Why

- A value that differs between users of one community is a fingerprint. Today each is a compile-time constant, so changing one means rebuilding every portal and dropspot, and no two communities can differ.
- Several values derive from others, such as the quorum from q and N, or the plaintext length from the slot size. In code these relations are repeated by hand at each use.
- Multiple communities, run by different people, are expected to choose their own values within the specified bounds.

## The manifest

A manifest is one complete set of values under one version identifier.

- Code MUST NOT fix a value the manifest covers. It obtains the value from a loaded manifest. A reference manifest ships with the code.
- A manifest version identifies exactly one set of values. Changing any value makes a new version. Versions use semantic versioning.
- A community's manifest is fixed when the community is minted. A community never changes version; a new version means minting a new community.
- Each value has a type and hard bounds. Each relation between values, such as the relations in the Dropspot core specification, is checked when the manifest loads.
- A derived value is computed from the values it depends on and never listed separately.
- A portal or dropspot MUST refuse to operate under a manifest that fails any check.

Each value has one scope:

| Scope | Meaning |
| --- | --- |
| Community | MUST be identical for every portal and dropspot in a community. A difference is a fingerprint. |
| Protocol | MUST be identical for two portals to interoperate. Fixed by the community's version. |
| Local | A portal MAY choose its own value within the manifest's bounds. The value is not observable by others, or the manifest accepts that it is. |

## Inventory

The scope column is a first draft.

**Community and dropspot**

| Value today | Where | Scope |
| --- | --- | --- |
| 16 dropspots (N) | `DROPSPOT_COMMUNITY_SIZE`, `portal/src/dropspot.rs` | Community |
| 16 slots per dropspot (M) | `DROPSPOT_SLOT_COUNT` | Community |
| 65536-byte slot (S) | `DROPSPOT_PACKET_BYTES` | Community |
| Quorum cap M / 4 | `MAX_QUORUM_WIDTH`; replaced by q | Community |
| Contiguous rounds 1..=4 per grant | `ChannelGrant::quorum_width`; becomes P | Community |
| 1 s round and re-read interval | `DROPSPOT_ROUND_INTERVAL`, `portal/src/transport/mod.rs`; splits into T and L | Community |
| 5 s dropspot request deadline | `DROPSPOT_REQUEST_TIMEOUT` | Community |
| Port 80 for a well-known host | `DropspotCommunityConfig::well_known_host` | Community |
| Target names `dropspot-00`..`dropspot-15` | `well_known_host_at` | Community |
| SNI `dropspot.invalid` for IP literals | `DROPSPOT_IP_SNI`, `portal/src/transport/h3.rs` | Community |
| Paths `/dropspot/v1/endpoint/{n}/post` and `/read` | client and `portal-dropspot-server` | Community |
| Snapshot framing widths: U8 count, U8 slot, U64 revision, U32 length | `portal/src/transport/dropspot_wire.rs` | Community |
| ALPN `h3` | dropspot client and server, tunnel | Protocol |

**Discovery**

| Value today | Where | Scope |
| --- | --- | --- |
| Magics `PDP2`, `PRB2` | `PDP_MAGIC`, `RENDEZVOUS_MAGIC` | Protocol |
| 312-byte bootstrap and 333-byte message limits | `MAX_BOOTSTRAP_BYTES`, `MAX_MESSAGE_BYTES` | Protocol |
| 64-byte signature, 32-byte encapsulated key, 16-byte tag, 40-byte header | `portal/src/discovery/packet.rs` | Protocol |
| Labels `portal.discovery.context.v2`, `.signature.v2`, `.hpke.v2` | `portal/src/discovery/packet.rs` | Protocol |
| HPKE suite `0x0020`, `0x0001`, `0x0003` | `DiscoveryKem`, `DiscoveryKdf`, `DiscoveryAead` | Protocol |
| 32-byte session nonce and keys | `RendezvousBootstrap`, `portal/src/trust/keys.rs` | Protocol |
| Name limits 253 and 63 bytes; channel id and domain 255 bytes | `portal/src/trust/names.rs`, `policy.rs`, `channel.rs` | Protocol |
| 64 KiB canonical value limit | `MAX_CANONICAL_VALUE_BYTES` | Protocol |

**Tunnel**

| Value today | Where | Scope |
| --- | --- | --- |
| Paths `/portal.v2.Portal/Time` and `/Time/Confirm`; `portal-*` header names | `portal/src/tunnel/headers.rs` | Protocol |
| Labels `EXPORTER-Portal-Authorization-v2`, `portal.tunnel.context.v2`, `portal.tunnel.proof.v2`; role texts | `binding.rs`, `portal/src/trust/proof.rs` | Protocol |
| Proof stages 1..5 and their field widths | `ProofStage` | Protocol |
| 250 ms clock uncertainty | `DEFAULT_TIME_CLOCK_UNCERTAINTY_MILLIS` | Protocol |
| Close code `0x100` and its reason text | `client.rs`, `server.rs` | Protocol |
| 16-byte leaf serial | `portal/src/tunnel/credentials.rs` | Protocol |
| TLS 1.3, two cipher suites, ECDSA P-256 SHA-256 | `listener.rs`, `rustls_verifiers.rs` | Protocol |
| 255-byte action id | `is_valid_action_id` | Protocol |

**Lifecycle**

| Value today | Where | Scope |
| --- | --- | --- |
| Leaf lifetime 3600 s, peer leaf span 86400 s, publication lifetime 3600 s, handshake budget 30 s, connection 3600 s, clock skew 30 s | `LifecycleParameters::default` | Local |
| Caps: 64 handshakes, 64 publications, 4096 buffered candidates, 256 pending verifications | `LifecycleParameters::default` | Local |
| Limits 31536000 s and 1000000 | `MAX_PROFILE_DURATION_SECONDS`, `MAX_RESOURCE_CAP` | Local |

**Not yet in code**

| Value | Source | Scope |
| --- | --- | --- |
| q, P, T, G, L and the poll noise | Dropspot core specification | Community |
| The ordered list of dropspots; a position in it is the dropspot index of the [Dropspot binding proposal](Dropspot%20binding%20proposal.md) | Dropspot core specification | Community |
| Knock nonce lifetime (G) and the live nonce bound ceil(G / T) | Portal knock proposal | Community |
| Dial-address limit per pitch | spec/steps/04-publish.md | Community |

## Open items

- [ ] How a manifest is published and authenticated, and how a portal learns which manifest a community uses.
- [ ] Whether protocol-scope values, such as labels and suite identifiers, are listed in the manifest or fixed by the community's version.
- [ ] Whether local-scope lifetimes that are visible on the wire, such as connection lifetime, must become community scope.
- [ ] Whether pitches bind to the manifest version, so that a pitch made under one manifest cannot be counted under another.
- [ ] Manifest encoding, and whether the reference manifest is embedded or loaded.
