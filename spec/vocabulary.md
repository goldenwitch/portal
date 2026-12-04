# Portal Vocabulary

This is the canonical vocabulary for the Portal contracts. A rendezvous has
two roles, pitcher and catcher; no other names are used for them.

The key words "MUST", "MUST NOT", "REQUIRED", "SHALL", "SHALL NOT", "SHOULD",
"SHOULD NOT", "RECOMMENDED", "NOT RECOMMENDED", "MAY", and "OPTIONAL" in the
Portal specifications are to be interpreted as described in BCP 14
(RFC 2119, RFC 8174) when, and only when, they appear in all capitals, as
shown here.

## Objects

- **Portal**: the runtime object opened from a `portal.key` file. It owns the
  validated `PortalKey`, one session, and that session's publications and
  tunnels. It may carry both role capabilities, and acts as exactly one role
  in a rendezvous.
- **PortalKey**: the verified community, `group_label`, `group_secret`, and
  any group extensions stored in the secret `portal.key` file. A `PortalKey`
  is a credential, not a runtime Portal.
- **Group**: the portals opened from copies of the same `PortalKey`.
- **Rendezvous**: one pitcher and one catcher of the same group finding each
  other.
- **Community manifest**: the named, versioned setting definition for one community,
  one canonical byte string defined by [manifest.md](manifest.md).
- **Pitcher**: in a rendezvous, the portal that wants to be found. It writes to
  Dropspots and never reads them. In the tunnel it is the TLS server.
- **Catcher**: in a rendezvous, the portal that looks for the pitcher. It reads
  Dropspots and never writes to them. In the tunnel it is the TLS client.
- **Dropspot**: one shared store holding `slots_per_dropspot` slots of
  `slot_size_bytes` bytes. It supports exactly two operations: write one
  slot-sized value to a slot it chooses uniformly at random, and read all of
  its slots. It is not a Portal and does not authenticate, decrypt, or
  authorize Portal peers.
- **Community**: one agreed set of parameters, fixed by its minted community
  manifest, including the ordered list of Dropspots. Anyone who adopts the
  manifest joins the community.
- **Community parameters**: the settings in the
  [Settings table](settings.md). The core parameters are the settings the
  [discovery formalism](formalism.md#symbols) names; discovery uses them.
- **Extension**: a name and a value that an extension layer carries in a
  community's manifest or a group's `portal.key`, covered by the community
  hash or the `group_key`, and read by no step ([extensions](extensions.md)).
  An extension may be marked secret, which keeps its value out of every
  diagnostic.
- **Extension layer**: anything built on Portal that reads extensions, such
  as a protocol a group speaks over its sessions. It uses only what a
  `PortalKey` and a session expose, and no step depends on it
  ([extensions](extensions.md#extension-layers)).
- **Composition**: the components a community's Protocol block declares and
  the composition role each one fills ([manifest](manifest.md#composition)).
- **Component**: one algorithm of a composition: a type and its own
  configuration, declared once.
- **Composition role**: one use of an algorithm in the steps, such as
  `group_key`, filled by one component. It is not a rendezvous role.
- **Dropspot index**: a Dropspot's position in the community's list. Requests
  are addressed to an index, and pitches are bound to one.
- **Slot**: one cell of `slot_size_bytes` bytes in a Dropspot.
- **Dropspot snapshot**: the `slots_per_dropspot` slots returned by one read,
  in slot order.
- **Pitch**: one sealed message from a pitcher, exactly one slot in size and
  bound to one Dropspot index. Every byte is indistinguishable from random to
  anyone without the keys.
- **Publication**: one sequence of rounds from a pitcher, named by a random
  publication id. Each publication is an independent axis; a pitcher may run
  several in parallel, and a restart begins a new one.
- **Round**: one numbered emission within a publication: one pitch to each of
  `dropspots_written_per_round` Dropspots chosen uniformly at random, each
  bound to the Dropspot it is written to, sharing one round number. Each
  pitch carries a share of every window that covers its round. The round
  number is the round's coordinate on its publication's axis, starting at 0.
- **Window**: `window_rounds` contiguous rounds of one publication, numbered
  by its last round. Its key is shared over the grid of its rounds and
  Dropspots, and seals the addresses where the pitcher accepts knocks.
- **Poll**: the catcher's `dropspots_read_per_poll` read loops, each reading
  a Dropspot chosen uniformly at random.
- **Quorum**: `quorum_dropspot_count` distinct Dropspot indices and
  `round_quorum_count` distinct rounds of one window
  ([constraints](manifest.md#constraints)).
- **Observed window**: a window whose key the catcher has rebuilt from
  correctly opened pitches that meet the quorum.
- **Knock**: the first packet a catcher sends directly to a pitcher, keyed by
  an observed window's key.
- **Session**: one conversation between two portals that outlives the tunnels
  that carry it (Step 12).
- **Stream**: one ordered, reliable byte stream each way within a session,
  opened by either side and independent of the session's other streams
  (Step 12).

## Handoffs

- **Publication handoff**: an active publication, emitting one round every
  `round_period_ms` (Step 4).
- **Discovery**: an observed window's publication id, window number, key, and
  addresses (Step 9).
- **Direct contact**: the catcher knocks each address of an observed window
  and begins the tunnel handshake only after a valid reply. The pitcher
  answers only a valid knock, at most once per window.
- **Ready tunnel**: the HTTP/3 connection authenticated by both pinned keys,
  with its two pins (Step 11).

The publication belongs to the pitcher of a rendezvous and the discovery to
its catcher; a portal never holds both for the same rendezvous.

## Terms

- **Fire-and-forget**: a write launched with the rest of its round, never
  awaited and never sent again, whose outcome is kept only as telemetry.
- **Witnessed time**: the pitcher's own clock when it emits a round.
- **Handoff**: what one step produces for the step that follows it.
- **Telemetry**: per-write or per-attempt outcome data that supports
  observation and diagnosis.

## Trust

- **Minting**: producing, before runtime operation, a community's files
  (Step 1) or a group's `PortalKey` (Step 2). Whoever mints is the minter.
- **Preshared trust**: the `group_key`, which every member derives from the
  verified community hash, `group_label`, `group_secret`, and any group
  extensions. Only group
  members receive the secret. [Step 2](steps/02-mint-portal.md) provisions
  the label and secret.
- **Tunnel key**: a fresh key pair for one connection, whose pin the knock or
  reply carries and which TLS presents as a raw public key. The private key
  remains portal-local.
- **Active publication**: a publication the pitcher keeps, with its windows'
  keys and addresses, while it emits rounds and answers knocks.
- **Pin**: the hash of a tunnel key's `SubjectPublicKeyInfo` that a knock or
  reply carries (Step 10).
- **Session key**: a fresh key pair for one side of one session, whose
  signature of a tunnel's two pins joins that tunnel to the session
  (Step 12). The private key remains portal-local.
- **Agreement key**: a fresh key pair for one side of one session, from which
  the two sides derive their rejoin key (Step 12). The private key remains
  portal-local.
- **Rejoin key**: the key only a session's two sides can derive, which takes
  `group_key`'s place in their discovery once the session has started
  (Step 12).
- **Runtime trust independence**: local verification of discovery, tunnel
  establishment, and tunnel use from the `PortalKey` and peer evidence.

The [trust contract](trust.md) owns these roles' security requirements; the
[steps](index.md#steps) define their concrete realization.
