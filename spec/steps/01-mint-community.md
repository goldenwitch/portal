# Step 1: Mint a community

A minter chooses a URI as the community's name, a version, an ordered list of
Dropspots by IP address, and the settings outside the fixed Protocol block,
and mints them into the manifest: one canonical byte string, since the
manifest grammar admits exactly one form for each community. The community is
stored as two files with one name: `NAME.community` holds the manifest and
`NAME.hash` holds its community hash. The hash is the community's identity,
so changing anything, even the name, makes a different community.
`portal-cli mint` mints a community from a TOML source.

- A community MUST be exactly one manifest, holding its name, its version, its
  ordered Dropspot list, and a value for every setting.
- Every parameter that can vary MUST be a manifest setting, and the rules for
  interpreting a manifest MUST be the same for every community.
- The Dropspot list MUST name the Dropspots the community uses, by `host`, and
  a Dropspot's index MUST be its zero-based position in the list.
- The manifest MUST stay fixed once the community is minted; any change MUST
  be minted as a new community.
- The community hash MUST identify the community: communities whose manifests
  differ, even only in name or version, MUST NOT interoperate.

## Hands on

`NAME.community` and `NAME.hash`, which Step 2 takes as input.
