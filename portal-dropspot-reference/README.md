# Portal dropspot reference

`portal-dropspot-reference` launches one standalone Dropspot service using the
native QUIC/HTTP/3 transport from `portal-dropspot-server`. One reference process
owns one assigned Dropspot and its 16-slot storage state; a deployment community
starts one process per independent Dropspot fault domain. The listener uses UDP.

Run it locally on a non-privileged port:

```powershell
cargo run -p portal-dropspot-reference -- 0.0.0.0:4646
```

The optional `--endpoint INDEX` argument assigns the process its Dropspot endpoint index;
the default is `0`.

The `community_e2e` integration test launches 16 reference processes with separate
listeners and storage instances, then exercises the dropspot-to-tunnel path and a
one-process fault scenario.