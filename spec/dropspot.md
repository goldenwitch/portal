# Portal Dropspot contract

This document specifies the Dropspot community storage and Portal rendezvous
behavior implemented by the `portal` Dropspot module and its transport adapters.
The Dropspot model is transport-neutral; wire formats belong to the adapter that
carries the Dropspot operations.

## Opaque Dropspot surface

The Dropspot community has these fixed limits:

- 16 Dropspots (`DROPSPOT_COMMUNITY_SIZE`), indexed by `DropspotEndpoint`;
- 16 slots per Dropspot (`DROPSPOT_SLOT_COUNT`);
- 64 KiB exact packet size (`DROPSPOT_PACKET_BYTES`);

`DropspotEndpoint::from_index` accepts indexes `0..16` and rejects `16` or
higher. `DropspotCommunityProfile::standard` contains every community endpoint
exactly once. `DropspotPacket` is opaque bytes at this layer, and every accepted
packet is exactly `DROPSPOT_PACKET_BYTES` bytes. Dropspot requests are
intentionally unauthenticated: they carry no caller identity, credential, or
authorization header, and a Dropspot never decrypts or validates packet
contents.

`DropspotEndpointService` owns one Dropspot's 16 slots. `InMemoryDropspotCommunity`
owns the standard community of 16 `DropspotEndpointService` values and delegates
slot choice to a `SlotSelector`; `SystemSlotSelector` chooses a slot from system
entropy.

A write sends one fixed-size packet to one Dropspot. The server-side slot
selector chooses one slot; writing that slot replaces its previous record and
advances its revision. A read returns a `DropspotEndpointSnapshot` containing only
occupied slots. Empty slots are not represented.

## Slot assignment and flood asymmetry

Each Dropspot is asymmetric to flood if and only if it assigns slots randomly.
A write never names its slot; the server-side `SlotSelector` draws
the slot from entropy the caller cannot observe or influence. An honest
publisher therefore needs one write per Dropspot per round to place its packet,
while an adversary who wants to displace that packet cannot target its slot and
must overwrite every slot of every Dropspot faster than the reader polls. If
slot choice were deterministic, caller-supplied, or predictable from request
contents, one adversarial post per honest post would suffice and the asymmetry
would vanish. Every `DropspotCommunity` implementation and adapter must preserve
server-side unpredictable slot selection in production. `SlotSelector` and
`InMemoryDropspotCommunity::with_selector` stay public so adapters can supply their own
entropy source; deterministic selectors are test fixtures, and the reference
composition uses `SystemSlotSelector` for its single-Dropspot storage.

Random assignment also means a publisher may overwrite its own earlier packet
on the same Dropspot. Redundancy across Dropspots and rounds, not slot
persistence, carries an announcement to the reader.

The fixed 64 KiB packet size is what keeps each Dropspot an opaque kernel: every
write and every stored record looks the same, so the Dropspot cannot distinguish
bootstrap sizes, name lengths, address families, or padding from content, and
a flooder's packets are indistinguishable from honest ones except by count.
It also bounds the read amplification a flooder can impose: a reader fetches
whole Dropspot snapshots, so one snapshot is at most 16 slots x 64 KiB = 1 MiB
and the full community is at most 16 MiB.

## Scale

The three community scale parameters are Dropspot count, slots per Dropspot, and
packet size. Together with the quorum width they set the defensive asymmetry
(how many writes a flooder needs per honest write to displace an announcement
before the reader sees it) against capacity (how many concurrent honest
publications the Dropspot community can carry). The current values are a starting point;
the intent is to find the scale at which the asymmetry still blocks flooding
while the community serves as many real users as possible. Changing scale changes
only the constants here and in the discovery packet profile; the contract
shape does not change.

A portal's required quorum width MUST be at most one quarter of the slots a
Dropspot has (`DROPSPOT_SLOT_COUNT / 4`, currently 4). Above that, a modest
flood on one Dropspot can starve honest quorum formation faster than
random slot assignment protects it.

The native `portal-dropspot-server` adapter carries each assigned Dropspot over
QUIC/HTTP/3, the same stack the direct tunnel uses. The standard community has
one reference process and one transport target per Dropspot:

```text
POST /dropspot/v1/endpoint/{0..15}/post
POST /dropspot/v1/endpoint/{0..15}/read
```

Responses are:

- post success: `204 No Content`;
- post over the fixed packet size: `413 Payload Too Large`;
- post below the fixed packet size: `400 Bad Request`;
- read with no occupied slots: `204 No Content`;
- read with a snapshot: `200 OK` and a compact binary snapshot body;
- invalid endpoint: `400 Bad Request`;
- unsupported method or operation: `405 Method Not Allowed`.

The storage model itself does not encode or decode snapshots. The native
adapter uses a compact binary snapshot framing: one slot count byte followed by
records containing a slot byte, a little-endian revision, a little-endian byte
length, and the raw packet bytes. Other adapters may use a different wire
format as long as they preserve endpoint, slot, revision, and opaque packet
bytes. Every adapter must reject slot indexes outside `0..16`, packet lengths
other than 64 KiB, and duplicate slot indexes before constructing a
`DropspotEndpointSnapshot`.

Each Dropspot offers this contract and nothing else: a read returns all occupied
slots of that Dropspot; a write stores one packet in one randomly chosen slot.
The Dropspot requests no client certificate, credential, or authorization header,
and it emits no logs, telemetry, or diagnostics of any kind. Its QUIC listener
presents a certificate that callers do not verify: the Dropspot is hostile storage
by contract, so authenticating it would add nothing, and packets are already
encrypted to their recipient. Network metadata (caller addresses, timing,
packet sizes) is visible to the Dropspot and to the path; the Dropspot's guarantee
is that it learns no identity, channel, or bootstrap content.

## Dropspot configuration

`DropspotServerTarget::new` rejects an empty id or address.
`DropspotCommunityConfig::new` requires exactly `DROPSPOT_COMMUNITY_SIZE`
servers and rejects duplicate server ids. Each configured server target is one
Dropspot community member and one independent
fault domain in the CI composition: it owns its listener and storage state.
The CI community starts one reference process per target, each with one native
listener and one Dropspot's storage state.
Production Dropspot exposure uses `portal-dropspot-reference` processes. The public
`portal-dropspot-server::run` entrypoint owns the fixed reference storage and
accepts a listen address and the assigned Dropspot endpoint index; storage injection belongs to internal
transport tests.
`well_known_host` accepts either a canonical DNS name (the
[provisioning grammar](authentication.md#provisioned-profile), lowercase only)
or an IP literal (dotted IPv4 or bracketed IPv6) and expands one origin to the
16 `dropspot-00` through `dropspot-15` logical targets on port 80. Whitespace,
scheme, userinfo, port, path, query, fragment, and trailing dots are rejected
with a typed error. `well_known_host_at` provides an explicit port; IP literals
serve local and private deployments. DNS names are resolved and used as the
QUIC SNI; IP literals are used directly as the connect address and use the
fixed unverified SNI `dropspot.invalid`.

One logical Dropspot request has a single five-second deadline shared by DNS
resolution, every sequential address QUIC connect attempt, HTTP/3 request setup,
and response collection. Each source binding in a fanout is an independent
logical request with its own budget. A deadline error names the phase in which
it expired. The Dropspot community provides peer discovery storage; tunnel certificate
validation and QUIC/HTTP/3 authentication belong to the direct Portal tunnel.

## Authenticated rendezvous

`DropspotRendezvousProvider::publish_forever` creates one channel generation and
fire-and-forget dispatches every required round to every community endpoint in parallel.
Each round/Dropspot write is independent. `publish_once` completes at the
dispatch boundary. Runtime tasks record per-endpoint outcomes as telemetry, and
the `Announced` state records the dispatch handoff. The publisher advances by
the channel's required-round window and waits one second between dispatch
windows.

`resolve` reads Dropspot snapshots concurrently. It retains authenticated
candidates across reads and asks `QuorumAccumulator` for a block with all of
these properties:

- one generation and one payload;
- one authenticated channel/peer-policy context;
- the channel's required number of contiguous rounds;
- a distinct endpoint identity assigned to every round;
- a generation/round position allowed by the previous committed block;
- among the blocks buffered at that moment, the highest generation, then the
  highest start round.

Selection is first-satisfactory over buffered evidence: `resolve` returns the
first block that satisfies these properties. Generation is a per-publication
random tiebreak, not chronology. Committed history lives for one `resolve`
call; a new call starts with an empty accumulator. Re-resolving the same
active publication is allowed and expected for reconnect; freshness is
enforced by the tunnel's active-publication authorization, not by the reader.

A block is committed only after its payload decodes as a valid
`RendezvousContext`. Commit advances continuous decryption. Payload decode
failure rejects the block and resets the decryption streak. Failed or empty
Dropspot reads are retried, and Dropspots that return authenticated candidates
are also re-read while a quorum is incomplete; authenticated candidates remain
buffered. The default implementation delays each re-read by the one-second
`DROPSPOT_ROUND_INTERVAL`; failed, empty, and authenticated Dropspots are
re-enqueued until a block is returned or the resolve operation is cancelled.
Identical authenticated endpoint/generation/round/payload tuples are
deduplicated while buffered. The profile's maximum buffered-candidate cap is
enforced, and exhaustion returns `CapacityExceeded` rather than silently
evicting candidates.

The rendezvous payload carries the bootstrap defined by the Portal contract.
Recipient encryption, sender authentication, and the Dropspot adversary model
follow the [discovery trust contract](trust.md#discovery) and its
[packet profile](authentication.md#discovery-packet). Candidate grouping retains
the authenticated channel/peer-policy context. The Dropspot community supplies
storage and delivery; each portal verifies discovery using its local
credentials and policy. Tunnel certificates are exchanged directly under the
[tunnel credential contract](trust.md#tunnel-credentials).

The [publication and replay lifetime](authentication.md#publication-and-replay-lifetime)
defines active publication ownership, retirement, and reconnect authorization.
Publication registers its bootstrap and intended peer grant before dispatch.

The executable proof is in `portal/src/dropspot.rs`, `portal/src/quorum.rs`,
`portal/src/transport/rendezvous.rs`, `portal/tests/public_surface.rs`, and the
`portal-dropspot-server` end-to-end scenario. CI starts the Dropspot community and tunnel on
ephemeral local listeners for that scenario.
