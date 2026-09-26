# Community manifest proposal

2026-09-22

## Scope and status

This proposal defines the community manifest: the versioned setting definition
for one Portal community. It covers the settings in the [Portal Settings
table](../spec/index.md#settings), including the Dropspot core parameters,
protocol settings, and bounds for Local choices.

The Settings table is authoritative for setting names and scopes. This
proposal defines how those settings form a manifest; it does not choose
pending reference values or specify how a manifest is published or
authenticated.

The initial community configuration and local manifest representation is TOML.
It is a single document containing the ordered Dropspot list, all
Community- and Protocol-scope values, and bounds for every Local-scope value.
Derived values are calculated from their inputs and are not configuration
fields. The TOML document is not, by itself, an authenticated publication.
If future requirements outgrow TOML, define an ABNF grammar before replacing
this format.

The words MUST, MUST NOT, SHOULD and MAY are used as in RFC 2119. Open items
carry no normative weight.

## Why

- Every member of a community uses the same Community-scope values, and
  interoperating Portals use the same Protocol-scope values.
- Cross-setting relations must be checked together, and derived values must
  have one unambiguous source.
- Separate communities may choose different valid settings without changing
	the rules for interpreting them.

## The manifest

A community manifest is the complete setting definition for one community
version under the scopes in the [Portal Settings table](../spec/index.md#settings).
It contains one value for every Community- and Protocol-scope setting and the
allowed bounds for every Local-scope setting. A Portal chooses its Local values
within those bounds; those choices do not change the manifest.

- The manifest version identifies its Community and Protocol values and Local
  bounds under the scope assignments in the Settings table. Changing a scope
  assignment, any Community or Protocol value, or a Local bound requires a new
  semantic version and a new community. A Portal may change a Local value
  within its bounds without changing the manifest.
- Every setting has a type and hard bounds. A Portal or Dropspot MUST validate
  the settings and cross-setting relations before operating. A derived value is
  computed from its inputs and is not independently specified.
- A Portal or Dropspot MUST reject a manifest that is incomplete or violates a
  setting bound or cross-setting relation.
- The community version selects the protocol settings and schemas. No message
  carries a version marker or reserves room for additions.

## Open items

- [ ] How a manifest is published and authenticated, and how a portal learns which manifest a community uses.
- [ ] Whether Local values observable to other community members may remain
  Local when the manifest accepts that observability, or must use Community or
  Protocol scope.
- [ ] Whether pitches bind to the manifest version, so that a pitch made under one manifest cannot be counted under another.
