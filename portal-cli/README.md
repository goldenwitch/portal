# portal-cli

`portal-cli` mints and validates communities
([Step 1](../spec/steps/01-mint-community.md)) and portal keys
([Step 2](../spec/steps/02-mint-portal.md)); `--help` describes each command.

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

`init` copies [the example source](examples/manifest.toml). A source holds every
manifest setting but the [Protocol block](../spec/manifest.md#grammar), which
`mint` adds, and its comments, spacing, and line endings leave the community it
mints unchanged.

On Unix, `mint-key` creates `portal.key` with mode `0600`; on Windows, the file
inherits the output directory's access-control list.
