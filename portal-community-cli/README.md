# portal-community

`portal-community` is the entry point for defining a Portal community. It keeps
one TOML document as the source for the ordered Dropspot list, Community and
Protocol settings, Local bounds, and the capacity assumption used to check the
Dropspot feasibility relation.

## Workflow

```powershell
cargo run -p portal-community-cli -- init community.toml
# Edit the one TOML document; the initializer marks unresolved choices.
cargo run -p portal-community-cli -- validate community.toml
cargo run -p portal-community-cli -- mint community.toml
```

`manifest.version` is the only Portal community/protocol version. `init` creates
the draft; pass `--force` when replacing an existing file.
`validate` reports missing decisions as well as invalid bounds and relations.
`mint` validates a complete community manifest and records derived values such
as the quorum count and frozen community hash in the same document. A
community's SemVer version and settings are fixed at minting; changing them
requires a new community version. `validate` verifies a stored hash, so edits
to a minted document are reported as a hash mismatch; the CLI will not remint
an already-frozen document in place.
The minted document is the required community input to the subsequent
Portal-minting step. Resolve open cryptographic choices and verify runtime
support before deploying the manifest.

## TOML structure

- `[manifest]` contains the semantic community version, `hash_strategy`, and
  `community_hash`; `version` must be SemVer. The initializer leaves the hash
  empty, and `mint` fills it using Portal's shared canonical SHA-256 helper.
- `[[dropspots]]` entries are ordered; their positions are the protocol indexes.
  Each entry names its storage state and target.
  `fault_domain` is optional when unknown; validation warns when independence
  cannot be assessed or when indexes share a domain.
- `[community]` holds Community-scope values and core inputs. `N` is derived
  from the Dropspot list, and the quorum count is derived from its rational
  numerator/denominator.
- `[protocol]` holds the fixed protocol values and the protocol decisions that
  remain open, including `KM` sharing and the correct-opening proof.
- TLS key-exchange and cipher-suite arrays are treated as unordered sets of
  allowed alternatives.
- `[local_bounds.<setting>]` gives each Local setting's minimum, maximum, and
  whether its observability is accepted by the manifest.
- `[analysis]` records the assumed active-pitcher count used to check relation 2.
  It supplies the active-pitcher load estimate for the core feasibility check.

The initializer pre-fills documented reference values. Replace every empty
string and zero-bound placeholder with the community's choices before minting.
