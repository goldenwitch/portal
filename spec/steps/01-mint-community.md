# Step 1: Mint a community

A community is minted once. Everything later steps agree on without talking to
each other comes from here.

## Who

Whoever mints the community, and every portal and Dropspot that later joins it.

## Settings

Every [Community-scope setting](../index.md#settings) is fixed at this step.
The community version also fixes its Protocol-scope values and Local-scope
bounds. Each Portal chooses its Local values within those bounds.

## Requirements

- A community consists of an ordered list of N Dropspots and one versioned
  manifest. The [Settings table](../index.md#settings) defines every setting
  and its scope. One TOML community document is the input to minting and the
  configuration passed to later steps; it contains the ordered list, all
  Community and Protocol values, and bounds for every Local setting.
- Community parameters are exactly the settings marked Community in that
  table. The Dropspot core parameters are the subset N, M, S, q, P, T, G, L,
  and the poll-schedule noise.
- Separate communities may choose different valid settings; the rules for
  interpreting a manifest are the same for every community.
- Every Portal and Dropspot in the community uses identical Community values.
  Interoperating Portals use the Protocol values fixed by the community
  version. Local values may differ by Portal, but MUST be within the bounds in
  the manifest; they are not per-channel or per-grant settings.
- Each Portal and Dropspot MUST validate the manifest's completeness, setting
  types, bounds, and cross-setting relations before operating. Derived values
  are computed from their inputs, not independently configured. An invalid
  manifest MUST be rejected, and a Portal MUST reject any Local value outside
  its manifest bounds.
- Every Portal and Dropspot obtains each value the manifest covers from its
  verified manifest.
- The core parameters satisfy the bounds and relations of the
  [Dropspot core specification](../../proposals/Dropspot%20core%20specification.md#parameters).
  q is a fraction with no fixed floor; the quorum is `ceil(q x N)`. A higher q
  raises the capture floor (relation 3), a lower q raises the flood cost
  (relations 7 and 8), and relation 2 must hold.
- A Dropspot's index is its position in the community's list. Indexes are
  public community parameters.
- The list, scope assignments, Community and Protocol values, Local bounds, and
  semantic version are fixed when the community is minted. Changing any of
  them, or moving to a later protocol level, requires a new version and
  community. No message reserves room for additions or carries a version
  marker. Changing a Portal's Local value within its bounds does not change the
  community version.
- Minting records `manifest.hash_strategy` and `manifest.community_hash` in
  the same document, computed as defined in
  [Community manifest identity](../encoding.md#community-manifest-identity).
  The hash covers the canonical manifest and its semantic
  version; it excludes only planning data, derived values, and the stored hash
  itself. Every Portal minter MUST verify this hash before using the manifest.
  Editing a minted setting without updating the identity is invalid; changing
  settings requires minting a new semantic version and community.

**Dropspot targets and fault domains**

- Each entry in the ordered list identifies one Dropspot index, server target,
  and storage state. Targets SHOULD be placed in separate fault domains.
- Targets in one fault domain remain distinct Dropspot indices: N, quorum, and
  the capture and withholding floors count indices, not domains. A common
  failure or control point can affect every index in its domain; the quorum
  formulas do not by themselves establish a minimum number of independent
  fault domains.

## Hands on

The complete minted TOML community manifest, including the ordered Dropspot
list, every Community and Protocol value, and bounds for every Local setting,
to every later provisioning step. Each Portal minter uses this manifest as a
required input.

`portal-community init` creates the TOML draft, `portal-community validate`
checks completeness and relations, and `portal-community mint` validates a
complete document and records derived values such as the quorum count and the
frozen community hash. The resulting manifest is the required input to Portal minting in
[step 2](02-mint-portal.md).

## Source

[Dropspot core specification](../../proposals/Dropspot%20core%20specification.md):
Core parameters, Parameters.

## Pending

- How a manifest is published and authenticated, and how a portal learns which
  manifest a community uses.
- The capture floor and flood cost a community must reach, which set q.
- The reference community's q, P, T, G, L, poll noise, and dial-address limit.
- Whether portals must use a community as a whole.
