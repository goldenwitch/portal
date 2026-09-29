# Step 1: Mint a community

Specification version: 1.0.0

A community is minted once. Everything later steps agree on comes from here,
and the [discovery formalism](../formalism.md) prices its
[core parameters](../vocabulary.md).

## Who

Whoever mints the community, and every portal that later joins it.

## Settings

Every [setting](../settings.md) is fixed at this step.

## Requirements

- A community MUST be exactly one [manifest](../manifest.md): one canonical
  byte string holding the name, the version, the ordered Dropspot list, and a
  value for every setting.
- Every parameter that can vary MUST be a manifest setting. The rules for
  interpreting a manifest MUST be the same for every community.
- A Portal MUST accept a manifest only if it matches the
  [grammar](../manifest.md#grammar) and satisfies the
  [constraints](../manifest.md#constraints).
- Every Portal in the community MUST use the values of its verified manifest.
- Dropspots live in the commons. The list MUST name the Dropspots the
  community uses, each entry holding that Dropspot's host, and a Dropspot's
  index MUST be its position in the list.
- The name, the version, the list, and every setting value MUST stay fixed
  once the community is minted; a change to any of them MUST be minted as a
  new community.
- The minter MUST name the community with a URI and MAY choose any version
  the grammar admits. Communities whose names or versions differ MUST NOT
  interoperate, even when their settings are identical.
- Every Portal MUST identify the community by its
  [community hash](../manifest.md#community-hash), computed from the
  manifest's canonical form.
- The community hash MUST enter every discovery and tunnel context, so the
  settings define the community cryptographically. A Portal MUST NOT be able
  to decrypt another community's pitches.

## Hands on

The minted community's [files](../manifest.md#files), `NAME.community` and
`NAME.hash`, to every later provisioning step. The `.community` file is the
required input to Portal minting in [step 2](02-mint-portal.md).

A community starts as an annotated TOML source, which
[`portal-community`](../../portal-community-cli/README.md) mints into these
files.

## Pending

- A reference community manifest whose Dropspots are CI-deployed hosts, with
  its `dropspots_written_per_round`, `dropspots_read_per_poll`, `quorum`,
  `required_contiguous_rounds`, `round_period_ms`, `round_gap_limit_ms`,
  `mean_poll_interval_ms`, poll noise, and `dial_address_limit`.
