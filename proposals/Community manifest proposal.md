# Community manifest proposal

2026-09-22

## Scope and status

This proposal defines the community manifest: the setting definition
for one Portal community. It covers the settings in the [Portal Settings
table](../spec/index.md#settings), including the Dropspot core parameters,
protocol settings, and bounds for Local choices.

The Settings table is authoritative for setting names and scopes. This
proposal defines how those settings form a manifest and records pending
reference values and publication/authentication decisions under Open items.

The initial community configuration and local manifest representation is TOML.
It is a single document containing the ordered Dropspot list, all
Community- and Protocol-scope values, and bounds for every Local-scope value.
Derived values are calculated from their inputs rather than supplied as
independent settings. If future requirements outgrow TOML, define an ABNF
grammar before replacing this format.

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

## Frozen community identity

A minted manifest MUST contain `manifest.hash_strategy` and
`manifest.community_hash`. The strategy is `sha256-portal-manifest`; the
hash is 64 lowercase hexadecimal characters. The version and strategy are
part of the hashed document. Community minting and Portal minting MUST use the
same algorithm, and Portal minting MUST reject a missing, unsupported, or
mismatched identity. The community identity is not a signature and does not
settle how a manifest is published or authenticated.

For this strategy, parse the document as TOML values, remove the top-level
`analysis` and `derived` tables and `manifest.community_hash`, and retain all
other values. TOML formatting and table key order do not affect the hash.
Before encoding, sort the values of `protocol.tls.key_exchange`,
`protocol.tls.cipher_suites`, and `protocol.bootstrap_address_families` as
sets; their order is not semantically significant. Other array order is
significant.

The canonical value encoding uses one-byte tags: `01` string, `02` signed
integer, `03` finite IEEE-754 binary64, `04` boolean, `05` TOML datetime, `06`
array, and `07` table. Byte strings and element counts are prefixed by their
U32 big-endian length/count. Integers use I64 big-endian; finite floats use
their binary64 bits in big-endian order, with negative zero normalized to
positive zero; booleans use one byte (`00` or `01`); datetimes use their
canonical TOML string form. Arrays encode their count followed by their
elements. Tables encode their count followed by entries sorted by UTF-8 key
bytes; each entry contains the length-prefixed key and encoded value. A value
that cannot be encoded by these rules is invalid.

Let `C` be the encoded root table and `D` the ASCII bytes of
`portal.community.manifest`. The digest is
`SHA256(U32BE(|D|) || D || U64BE(|C|) || C)`. The stored lowercase hexadecimal
digest is excluded from `C`, so it can be verified without a recursive hash.
Changing any hashed value, including the semantic version, changes the
community identity; changing planning or derived data does not. Discovery
pitch and tunnel contexts bind this identity, so both also bind the manifest
version. This binding is required and is not a manifest option.

`manifest.version` is the only Portal community or protocol version. Values
such as TLS 1.3 and X.509 v3 identify external standards, while Cargo package
and dependency versions identify build artifacts; none is a Portal community
version.

## Open items

- [ ] How a manifest is published and authenticated, and how a portal learns which manifest a community uses.
- [ ] Whether Local values observable to other community members may remain
  Local when the manifest accepts that observability, or must use Community or
  Protocol scope.
