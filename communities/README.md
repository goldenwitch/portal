# Reference communities

Each reference community is a source and the `.community` and `.hash` files minted
from it ([manifest](../spec/manifest.md#files)). CI deploys each with its script and
runs portals through it; a test checks that the committed files are what their
sources mint.

| Community | Script | What it runs |
| --- | --- | --- |
| [`loopback`](loopback.toml) | [`ci/loopback.sh`](../ci/loopback.sh) | The simple case: Dropspots as processes on one host, and two members that both pitch and catch exchanging a message. |
| [`bridge`](bridge.toml) | [`ci/bridge.sh`](../ci/bridge.sh) | The hard case: Dropspots as containers on IPv4 and IPv6, a member that only pitches and one that only catches holding a conversation, and the catching one taken off the network partway through. |

In both, an outsider of another group reads the same Dropspots and finds no one.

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
