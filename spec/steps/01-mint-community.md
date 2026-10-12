# Step 1: Mint a community

A minter chooses a name, a version, an ordered list of Dropspots by IP address,
and a value for every setting, and mints them into the manifest: one canonical
byte string, because the manifest grammar admits exactly one form. A minted
community is two files: `NAME.community` holds the manifest and `NAME.hash`
holds its community hash. The hash is the community's identity, so changing
anything, even the name, makes a different community. `portal-cli mint` mints
a community from a TOML source.

- A community MUST be exactly one manifest, holding its name, its version, its
  ordered Dropspot list, and a value for every setting.
- Every parameter that can vary MUST be a manifest setting, and every
  community MUST interpret its manifest by the same rules.
- The name MUST be a URI. The version MAY be any version the manifest admits.
- Each entry of the Dropspot list MUST hold the `host` of a Dropspot the
  community uses, and a Dropspot's index MUST be its position in the list.
- The manifest MUST stay fixed once the community is minted; any change MUST
  be minted as a new community.
- The community hash MUST identify the community. Communities whose names or
  versions differ MUST NOT interoperate, even when their settings are
  identical.

## Hands on

`NAME.community` and `NAME.hash`, which Step 2 takes as input.
