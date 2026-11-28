# Step 3: Turn a portal key

Turning the key is the first thing a member does at runtime: it checks the
member's copy of `portal.key` and readies the `PortalKey` that discovery runs
on. Turning trusts nothing in the file until all of it checks out, so a
damaged or forged key fails here, before anything touches the network.

A member turns the `portal.key` that Step 2 minted. Turning decodes it, checks
every field, and yields the `PortalKey` the file holds.

```text
turn(path) -> PortalKey
    bytes = decode Hex(the file at path)
    split bytes exactly as portal_key into          # Step 2's key file
        manifest, community_hash, group_label, group_secret,
        group_extensions                        # empty when nothing follows
    check manifest matches the manifest grammar and satisfies its constraints
    check community_hash is manifest's community hash
    check group_label is nonempty UTF-8
    check group_secret is group_secret_bytes bytes
    check group_extensions is empty or Extensions of a valid set
    return PortalKey { manifest, group_label, group_secret, group_extensions }
```

- Decoding, splitting, and every `check` MUST fail with `InvalidPortalKey`,
  before any network activity.
- Turning MUST NOT modify `portal.key`.

## Consumes

- `portal.key`, from Step 2.

## Produces

- The `PortalKey`, including its `group_key` and its extensions.
