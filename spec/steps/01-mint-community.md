# Step 1: Mint a community

A community is minted once. Everything later steps agree on without talking to
each other comes from here.

## Who

Whoever mints the community, and every portal and Dropspot that later joins it.

## Settings

Every [Community-scope setting](../index.md#settings) is fixed at this step.
The manifest also fixes the Protocol-scope values and Local-scope bounds. Each
Portal chooses its Local values within those bounds.

## Requirements

- A community is one versioned manifest: an agreed set of parameters that
  includes the ordered list of N Dropspots. The [Settings table](../index.md#settings) defines every setting
  and its scope. The [manifest](../manifest.md) is one canonical byte string
  holding the ordered list, all Community and Protocol values, and bounds for
  every Local setting.
- Community parameters are exactly the settings marked Community in that
  table. The Dropspot core parameters are the subset N, M, S, q, P, T, G, L,
  and the poll-schedule noise.
- Separate communities may choose different valid settings; the rules for
  interpreting a manifest are the same for every community.
- Every Portal and Dropspot in the community uses identical Community values,
  and every Portal uses the manifest's Protocol values. Local values may differ
  by Portal, but MUST be within the bounds in
  the manifest; they are not per-channel or per-grant settings.
- Each Portal and Dropspot MUST accept a manifest only if it matches the
  [grammar](../manifest.md#grammar) and satisfies the
  [constraints](../manifest.md#constraints). Derived values are computed from
  their inputs and never stored. A Portal MUST reject any Local value outside
  its manifest bounds.
- Every Portal and Dropspot obtains each value the manifest covers from its
  verified manifest.
- The core parameters satisfy the bounds and relations of the
  [core parameters](../index.md#core-parameters).
  q is a fraction with no fixed floor; the quorum is `ceil(q x N)`. A higher q
  raises the capture floor (relation 3), a lower q raises the flood cost
  (relations 7 and 8), and relation 2 must hold for the active-pitcher count
  the community is minted for.
- A Dropspot's index is its position in the community's list.
- The list, scope assignments, Community and Protocol values, Local bounds, and
  semantic version are fixed when the community is minted. Changing any of
  them, including only the version, makes a new community, and a changed
  manifest carries a new version. No message reserves room for additions or
  carries a version marker. Changing a Portal's Local value within its bounds
  leaves the community unchanged.
- The [community hash](../manifest.md#community-hash) is computed from the
  manifest's canonical form. It identifies the community and is not stored in
  the manifest.

**Dropspot targets and fault domains**

- Each entry in the ordered list identifies one Dropspot index, server target,
  and storage state. Targets SHOULD be placed in separate fault domains.
- Targets in one fault domain remain distinct Dropspot indices: N, quorum, and
  the capture and withholding floors count indices, not domains. A common
  failure or control point can affect every index in its domain; the quorum
  formulas do not by themselves establish a minimum number of independent
  fault domains.

## Hands on

The minted manifest bytes and their community hash, to every later
provisioning step. Each Portal minter uses this manifest as a required input.

`portal-community init` creates an editable draft, `portal-community validate`
reports what keeps a draft from being a manifest, and `portal-community mint`
checks relation 2 for an assumed active-pitcher count, writes the manifest's
canonical form, and reports its community hash. The resulting manifest is the
required input to Portal minting in [step 2](02-mint-portal.md).

## Pending

- The reference community's q, P, T, G, L, poll noise, and dial-address limit.
