# Step 4: Publish

The pitcher registers what it wants to hand over and starts emitting rounds.

## Who

A pitcher session.

## Settings

| Setting | Used for |
| --- | --- |
| `quorum_dropspot_count` | `knock_material` share threshold |
| `dropspots_written_per_round` | The round's Dropspots and index-specific shares |
| `round_period_ms` | One round per period |
| Round coordinate (`U64`, starting at 0) | Round numbers within a publication |
| `dial_address_limit` | Maximum addresses in the bootstrap |
| Bootstrap schema and 32-byte publication nonce | The `bootstrap` |
| `publication_lifetime_seconds` | Publication expiry |
| `max_active_publications` | Registry cap |

## Requirements

**Bootstrap**

`RendezvousContext` carries the `bootstrap` a pitcher publishes. It is valid
only when:

- `addresses` are one or more distinct literal IP socket addresses, at most the
  dial-address limit, in the pitcher's order of preference, never names that
  need resolving;
- `server_name` is a canonical name selecting the pitcher's service identity;
- `publication_nonce` is exactly 32 bytes of secure entropy.

`RendezvousContext::new` generates the nonce; `new_with_nonce` accepts one for
deterministic tests. Its canonical bytes `bootstrap` follow the
[bootstrap schema](../encoding.md#bootstrap). `encode_dropspot_payload`
produces `bootstrap`; `decode_dropspot_payload` accepts only
bytes that also satisfy the constructor invariants and otherwise returns
`ProtocolError::InvalidMessage`.

**Registration**

- Before its first round, the pitcher registers an active publication holding
  `bootstrap`, its authorized catcher grant, and a monotonic expiry
  `publication_lifetime_seconds` ahead.
- The publication nonce identifies one `bootstrap` and grant within a profile
  snapshot.
  Registration rejects a nonce collision with different content or grant, and
  enforces `max_active_publications`. Re-registering the same bootstrap and
  grant returns the existing publication and keeps its original expiry.
- `PublicationRegistry` is cloneable; its clones share one nonce-keyed map and
  profile snapshot. `register`/`register_at` add or return an owning
  `PublicationHandle`; `lookup`/`lookup_at` authorize a catcher against a live
  nonce; `retire`, `retire_expired`/`retire_expired_at`, `retire_all`, and
  `replace_profile` remove entries; `active_len` reports the map size without
  sweeping. Register and lookup sweep expired entries lazily.

**Emission**

- `PortalSession::announce` registers the publication, starts emission, and
  completes at the dispatch boundary of the first round.
- The pitcher emits one round every `round_period_ms` while the publication is
  active. Each round goes to [step 5](05-seal-pitches.md).
- Each publication is an independent axis, identified by its publication nonce.
  A round's number is its `U64` coordinate on that axis: 0 for the first round
  and one more for each round after it. A publication ends before 2^64 rounds.
- Each round takes one witnessed time from the pitcher's own clock, strictly
  increasing with the round number.
- Each round chooses `dropspots_written_per_round` Dropspots uniformly at
  random from the list, fresh for every round.
- Before sealing each round, the pitcher MUST generate fresh `knock_material`
  containing a round key and a knock nonce, as specified in
  [step 10](10-knock.md). It MUST split `knock_material` into one
  index-specific share for each of the round's Dropspots, with threshold
  `quorum_dropspot_count`: any quorum of distinct shares reconstructs
  `knock_material`, and fewer shares reveal no information about it. Each
  pitch carries only its Dropspot's share.
- A pitcher may run several publications in parallel, up to
  `max_active_publications`. A restarted pitcher begins a new publication with
  a fresh publication nonce, so no round counter survives a restart.
- The pitcher never reads a Dropspot, and per-write outcomes are telemetry
  only.
- Emission stops when the publication retires ([step 14](14-retire-and-close.md)).

## Hands on

Each round's number, witnessed time, `bootstrap`, and the index-specific
shares of `knock_material`, to [step 5](05-seal-pitches.md).
