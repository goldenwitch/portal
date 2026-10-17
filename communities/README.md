# Reference communities

Each reference community is a source and the `.community` and `.hash` files minted
from it ([manifest](../spec/manifest.md#files)). Its script deploys every Dropspot
it lists, opens two members' portals and an outsider's through it, and checks that
the members' bytes crossed and the outsider found no one.

| Community | Script |
| --- | --- |
| [`loopback`](loopback.toml) | [`ci/loopback.sh`](../ci/loopback.sh) |
| [`bridge`](bridge.toml) | [`ci/bridge.sh`](../ci/bridge.sh) |

Both list private or loopback addresses, so they serve tests and local runs, not
the Internet. To deploy them on a Linux host:

```sh
cargo build --release -p portal-dropspot -p portal-cli
cargo build --release -p portal --example open
ci/loopback.sh
ci/bridge.sh   # needs Docker; PORTAL_BRIDGE_IPV6=0 without IPv6
```

To change a community, edit its source and mint it again:

```sh
portal-cli mint communities/loopback.toml --force
```
