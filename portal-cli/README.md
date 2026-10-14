# portal-cli

`portal-cli` is the single command-line entry point for the Portal provisioning
workflow: community manifest creation and validation, `PortalKey` minting, and
opening and validating `portal.key` as a runtime `Portal`. Runtime networking
and rendezvous operations are not implemented yet.

## Workflow

```powershell
cargo run -p portal-cli -- init manifest.toml
# Edit manifest.toml, which starts as the example community.
cargo run -p portal-cli -- validate manifest.toml
cargo run -p portal-cli -- mint manifest.toml
cargo run -p portal-cli -- validate manifest.community
cargo run -p portal-cli -- mint-key manifest.community --group-label team-a
cargo run -p portal-cli -- validate portal.key
```

- `init` copies [the example source](examples/manifest.toml); pass `--force`
  to replace an existing file.
- `validate` reads a `.community` file with the `.hash` file beside it and
  reports its name, version, Dropspot count, quorum counts, and community hash. For a
  source, it lists every missing, malformed, or unknown setting and every
  broken constraint.
- `mint` writes `NAME.community` and `NAME.hash` beside the source, or at a
  given `.community` path. It adds the fixed Protocol block and computes the
  quorum counts; neither appears in the source.
- `mint-key` reads a `.community` file and its matching `.hash`, draws the
  group secret from secure operating-system entropy, and writes a secret
  `portal.key` in the output directory. It never overwrites an existing key;
  mint a new group and distribute a new key to rotate. `validate` checks a
  `.key` file without printing its secret. On Unix, the file is created with
  mode `0600`; on Windows, it inherits the output directory's access-control
  list. The repository ignores files named `portal.key` to prevent accidental
  commits.

The source holds the manifest name and version, the ordered Dropspot list, the
community settings, and the lifecycle settings, with any comments and spacing
its authors want. A Dropspot's position in the list is its index.
