# Portal
Portal is a library that enables point to point peer tunneling without needing to announce your identity publicly.

Prefer reading files yourself and prefer reading the whole file to guessing the line count.

Write spec documents and step tests to the style in spec/style.md.

## Bacchus and .vine files
Use .vine files as you work to encode facts and tasks.
https://github.com/goldenwitch/bacchus/blob/main/docs/VINE/v1.2.0.md

## Prompting
When calling agents, use the minimal prompt you can imagine. Focus on outcomes and the abstraction level, let the agents reason for themselves and review their work for places you can improve, reduce, and consolidate.

## Hard Invariants
- Tunneling MUST be http/3 over QUIC.
- Discovery of peers MUST be done via the Dropspot community
- Each Dropspot has a strict contract:
    A. Write a provided single fixed size packet to a slot chosen uniformly at random.
    B. Read all of the slots that Dropspot has.
- A Dropspot write MUST NOT reveal which slot it replaced.
- Every Dropspot slot MUST start as random bytes.
- Each Dropspot MUST support access from clients that do not provide their identity
- Every portal and Dropspot in a community MUST use identical community parameters.
- A pitcher (the portal that wants to be found) MUST NOT read from Dropspots.
- A catcher (the portal looking for a pitcher) MUST NOT write to Dropspots.
- Every byte of a pitch MUST be indistinguishable from random to anyone without the keys.
- Each pitch MUST be sealed with the index of the Dropspot it is written to and opened with the index of the Dropspot it was read from.
- A window MUST count as observed only when its pitches open from at least the community's quorum of distinct Dropspots and its quorum of distinct rounds.
- A pitcher MUST NOT respond to direct contact that does not prove the preshared trust.
- A catcher MUST dial only literal IP addresses taken from a pitch.
- When attempting to discover a peer, portals SHOULD perform all of the rendezvouz operations in parallel.
- When starting up the tunnel, clock agreement MUST be negotiated as an offset, and that mutual offset SHOULD be valid for the rest of the tunnel's life.
- The pitcher MUST be able to verify that the catcher has consumed the correct number of contiguous rounds.