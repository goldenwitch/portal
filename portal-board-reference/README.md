# Portal board reference

`portal-board-reference` launches one standalone board service using the native
QUIC/HTTP/3 transport from `portal-board-server`. One reference process owns
one board service and its storage state; a deployment fleet starts one process
per independent board fault domain. The listener uses UDP.

Run it locally on a non-privileged port:

```powershell
cargo run -p portal-board-reference -- 0.0.0.0:4646
```

The `fleet_e2e` integration test launches 16 reference processes with separate
listeners and storage instances, then exercises the board-to-tunnel path and a
one-process fault scenario.