# Step 1: Mint a community

A community is a shared set of settings that portals use to find and reach
each other: the Dropspots they meet through, and every parameter of discovery
and tunnels. Its community hash is part of the key that decides who a portal
can talk to; the group, minted in Step 2, supplies the rest.

A minter chooses the community's name, a URI, and its version. It lists the
Dropspots by IP address and sets every setting the Protocol block does not
fix. Minting turns these into the manifest, one canonical byte string, and
stores it as two files with one name: `NAME.community` holds the manifest, and
`NAME.hash` holds its community hash. The hash is the community's identity, so
changing anything, even the name, makes a different community.
`portal-cli mint` mints a community from a TOML source.

- A community MUST be exactly one manifest, holding its name, its version, its
  ordered Dropspot list, and a value for every setting.
- Every parameter that can vary MUST be a manifest setting, and the rules for
  interpreting a manifest MUST be the same for every community.
- A community MAY carry [extensions](../extensions.md) for layers built on
  Portal. They are not settings, and no step reads them.
- The Dropspot list MUST name the Dropspots the community uses, by `host`, and
  a Dropspot's index MUST be its zero-based position in the list.
- A community MUST list only Dropspots whose settings equal its own.
- The manifest MUST stay fixed once the community is minted; any change MUST
  be minted as a new community.
- The community hash MUST identify the community: communities whose manifests
  differ, even only in name or version, MUST NOT interoperate.

## Consumes

- The name, version, Dropspot list, and settings the minter chooses.
- Any extensions the minter chooses.

## Produces

- `NAME.community` and `NAME.hash`.
