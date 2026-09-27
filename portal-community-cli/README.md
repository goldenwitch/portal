# portal-community

`portal-community` turns an editable TOML draft into a
[community manifest](../spec/manifest.md): one canonical byte string whose SHA-256
community hash identifies the community.

## Workflow

```powershell
cargo run -p portal-community-cli -- init draft.toml
# Fill every empty string and zero placeholder in draft.toml.
cargo run -p portal-community-cli -- validate draft.toml
cargo run -p portal-community-cli -- mint draft.toml community.toml --assumed-active-pitchers 100
cargo run -p portal-community-cli -- validate community.toml
```

- `init` writes the draft; pass `--force` to replace an existing file.
- `validate` reports a manifest's version, Dropspot count, quorum, and community
  hash. For a draft, it lists every missing, malformed, or unknown setting and
  every broken constraint.
- `mint` checks relation 2 for the assumed active-pitcher count, writes the
  manifest's canonical form, and reports its community hash. It adds the fixed
  Protocol block and computes the quorum count; neither appears in the draft.

The draft holds the manifest version, the ordered Dropspot list, the Community
settings, and the Local bounds. A Dropspot's position in the list is its index,
and an empty `fault_domain` means unknown; `validate` and `mint` warn when
fault domains are unknown or shared.
