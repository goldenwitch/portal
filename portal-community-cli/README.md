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

`init` refuses to overwrite an existing file unless `--force` is supplied.
`validate` reports missing decisions as well as invalid bounds and relations.
`mint` only accepts a complete draft, changes its status to `minted`, and adds
computed values such as the quorum count in the same document. A minted
community is immutable; changes require a new community version.

Minting is local document generation only. Publishing or authenticating the
manifest is not part of this CLI. Presence of a protocol choice does not prove
that a runtime implements it; open cryptographic choices must be resolved and
supported before deploying the minted manifest.

## TOML structure

- `[manifest]` identifies the document schema and semantic community version.
- `[[dropspots]]` entries are ordered; their positions are the protocol indexes.
  Each entry names its storage state and target.
  `fault_domain` is optional when unknown; validation warns when independence
  cannot be assessed or when indexes share a domain.
- `[community]` holds Community-scope values and core inputs. `N` is derived
  from the Dropspot list, and the quorum count is derived from its rational
  numerator/denominator.
- `[protocol]` holds the fixed protocol values and the protocol decisions that
  remain open, including `KM` sharing and the correct-opening proof.
- `[local_bounds.<setting>]` gives each Local setting's minimum, maximum, and
  whether its observability is accepted by the manifest.
- `[analysis]` records the assumed active-pitcher count used to check relation 2.
  It is a planning assumption, not a Community or Protocol setting.

The initializer pre-fills only documented reference/fixed values. Empty strings
and zero bounds are deliberate draft placeholders and cannot be minted.
