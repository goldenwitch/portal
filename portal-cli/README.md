# portal-cli

`portal-cli` is the single command-line entry point for the Portal provisioning
workflow: community manifest creation and validation, and `PortalKey` minting
and validation.

## Workflow

```powershell
cargo run -p portal-cli -- init manifest.toml
# Edit manifest.toml.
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
  source, it lists every missing, malformed, or unknown setting, or, once
  every setting reads, every broken constraint.
- `mint` writes `NAME.community` and `NAME.hash`
  ([Step 1](../spec/steps/01-mint-community.md)) beside the source, or at a
  given `.community` path.
- `mint-key` writes a group's secret `portal.key`
  ([Step 2](../spec/steps/02-mint-portal.md)) in the output directory, from a
  `.community` file and the `.hash` beside it, drawing the group secret from
  operating-system entropy. It never overwrites an existing key. `validate`
  checks a `.key` file without printing its secret. On Unix, the file is
  created with mode `0600`; on Windows, it inherits the output directory's
  access-control list. The repository ignores files named `portal.key` to
  prevent accidental commits.

A source MAY add an `[extensions]` table, and `mint-key --extensions FILE`
takes a group's from a file whose only table is `[extensions]`
([extensions](../spec/extensions.md)). Each value is a string, taken as its
UTF-8 bytes, or a table of `text = "..."` or lowercase hexadecimal
`hex = "..."`, with `secret = true` to mark a group extension secret. A
community extension cannot be secret. `mint` and `validate` report each
extension's name, size, and whether it is secret.

The source holds every manifest setting but the Protocol block, which `mint`
adds, with any comments and spacing its authors want; they, and its line
endings, leave the community it mints unchanged.
