# Reference communities

Each reference community is a source and the `.community` and `.hash` files minted
from it ([manifest](../spec/manifest.md#files)). CI deploys every Dropspot each one
lists, opens two members' portals and an outsider's through it, and checks that
the members' bytes crossed and the outsider found no one; a test checks that the
committed files are what their sources mint.

| Community | Dropspots | Deployment | Shape |
| --- | --- | --- | --- |
| [`loopback`](loopback.toml) | 8 on `127.0.1.1`-`127.0.1.8`, port 4433 | One process each ([`ci/loopback.sh`](../ci/loopback.sh)) | Full coverage, 4 KiB slots, 250 ms rounds |
| [`bridge`](bridge.toml) | 8 on `10.77.0.11`-`18` and 8 on `fd77:77::11`-`18`, port 443 | One container each on a dual-stack Docker network ([`ci/bridge.sh`](../ci/bridge.sh)) | The [reference values](../spec/settings.md): 16 slots of 64 KiB, 4 of 16 Dropspots written per round |

Both list private or loopback addresses, so they serve tests and local runs, not
the Internet. To deploy them on a Linux host:

```sh
cargo build --release -p portal-dropspot -p portal-cli
ci/loopback.sh
ci/bridge.sh   # needs Docker; PORTAL_BRIDGE_IPV6=0 without IPv6
```

To change a community, edit its source and mint it again. Comments and spacing
leave the community as it is; any change to a value, its name, or its version
makes a new community with a new hash.

```sh
portal-cli mint communities/loopback.toml --force
```
