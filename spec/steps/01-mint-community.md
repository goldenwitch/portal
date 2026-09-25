# Step 1: Mint a community

A community is minted once. Everything later steps agree on without talking to
each other comes from here.

## Who

Whoever mints the community, and every portal and Dropspot that later joins it.

## Settings

Every [community-scope setting](../index.md#settings) is fixed at this step.

## Requirements

- A community is an ordered list of N Dropspots together with M, S, q, P, T, G,
  L, the poll noise, the dial-address limit, and the community's version.
- Every portal and Dropspot in a community uses identical values. A value that
  differs between users is a fingerprint, so none of them is a per-user,
  per-channel, or per-grant setting.
- The values satisfy the bounds and relations of the
  [Dropspot core specification](../../proposals/Dropspot%20core%20specification.md#parameters).
  q has no fixed floor: a higher q raises the capture floor (relation 3), a
  lower q raises the flood cost (relations 7 and 8), and relation 2 must hold.
- A Dropspot's index is its position in the community's list.
- The list, every parameter, and the community's version are fixed when the
  community is minted. Changing any of them, or moving to a later protocol
  level, means minting a new community. No message reserves room for additions
  or carries a version marker.
- A community's version uses semantic versioning.
- The values come from the community's manifest, as proposed in the
  [Community manifest proposal](../../proposals/Community%20manifest%20proposal.md).
  Until the manifest exists, the reference community fixes N = 16, M = 16, and
  S = 65536.

**Community configuration**

- Each Dropspot is one server target and one fault domain: it owns its
  listener and storage state.
- `DropspotServerTarget::new` rejects an empty id or address.
  `DropspotCommunityConfig::new` requires exactly N targets, one per index in
  list order, and rejects duplicate server ids.
- Production exposure uses `portal-dropspot-reference` processes, each serving
  one assigned index. Storage injection belongs to internal transport tests.
- `well_known_host` accepts a canonical DNS name (the
  [provisioning grammar](02-mint-portal.md#canonical-names), lowercase only) or
  an IP literal (dotted IPv4 or bracketed IPv6) and expands one origin to N
  logical targets named `dropspot-00` onward on port 80. `well_known_host_at`
  provides an explicit port. Whitespace, scheme, userinfo, port, path, query,
  fragment, and trailing dots are rejected with a typed error.
- Targets expanded from one origin share one host and one fault domain, so the
  capture and withholding floors count them as a single Dropspot. One origin
  suits local and test deployments only.

## Hands on

The community parameters and the Dropspot list, to every later step.

## Source

[Dropspot core specification](../../proposals/Dropspot%20core%20specification.md):
Community parameters, Parameters.
[Dropspot binding proposal](../../proposals/Dropspot%20binding%20proposal.md):
The dropspot index.
[Community manifest proposal](../../proposals/Community%20manifest%20proposal.md):
The manifest.

## Pending

- How a manifest is published and authenticated, and how a portal learns which
  manifest a community uses.
- The capture floor and flood cost a community must reach, which set q.
- The reference community's q, P, T, G, L, poll noise, and dial-address limit.
- Whether portals must use a community as a whole.
