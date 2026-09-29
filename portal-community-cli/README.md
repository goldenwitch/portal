# portal-community

`portal-community` mints a community from a TOML source into its
[community manifest](../spec/manifest.md): one canonical byte string whose SHA-256
community hash identifies the community.

## Workflow

```powershell
cargo run -p portal-community-cli -- init manifest.toml
# Edit manifest.toml, which starts as the example community.
cargo run -p portal-community-cli -- validate manifest.toml
cargo run -p portal-community-cli -- mint manifest.toml
cargo run -p portal-community-cli -- validate manifest.community
```

- `init` copies [the example source](examples/manifest.toml); pass `--force`
  to replace an existing file.
- `validate` reads a `.community` file with the `.hash` file beside it and
  reports its name, version, Dropspot count, quorum, and community hash. For a
  source, it lists every missing, malformed, or unknown setting and every
  broken constraint.
- `mint` writes `NAME.community` and `NAME.hash` beside the source, or at a
  given `.community` path. It adds the fixed Protocol block and computes the
  quorum count; neither appears in the source.

The source holds the manifest name and version, the ordered Dropspot list, the
community settings, and the lifecycle settings, with any comments and spacing
its authors want. A Dropspot's position in the list is its index.
