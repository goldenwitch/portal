# Step 3: Open a portal

Opening is the first thing a running portal does: it turns a member's copy of
`portal.key` into a `Portal`, and every later step works through that
`Portal`. Opening trusts nothing in the file until all of it checks out, so a
damaged or forged key fails here, before the portal touches the network.

A member opens the `portal.key` that Step 2 minted. Opening decodes it, checks
every field, and yields a `Portal` that owns the `PortalKey` the file holds.
`Portal::open` opens a portal.

```text
open(path) -> Portal
    bytes = decode Hex(the file at path)
    split bytes exactly as portal_key into          # Step 2's key file
        manifest, community_hash, group_label, group_secret
    check manifest matches the manifest grammar and satisfies its constraints
    check community_hash is manifest's community hash
    check group_label is nonempty UTF-8
    check group_secret is group_secret_bytes bytes
    return Portal { PortalKey { manifest, group_label, group_secret } }
```

- Decoding, splitting, and every `check` MUST fail with `InvalidPortalKey`,
  before any network activity.
- Opening MUST NOT modify `portal.key`.
- A `Portal` MUST own its `PortalKey` for its whole life.

## Consumes

- `portal.key`, from Step 2.

## Produces

- A `Portal` that owns the `PortalKey`, including its `group_key`.
