# Portal runtime

`portal` is the shared Rust library. `portal-desktop` is the operator and board service. The private rescue-image repository owns `portal-rescue-endpoint` and `portal-rescue-supervisor`, which consume this shared runtime contract.

## Rescue lifecycle

The Rust supervisor owns the rescue lifecycle:

1. bring up hardware interfaces and DHCP;
2. publish the board rendezvous;
3. start the rescue endpoint;
4. keep the endpoint and wake publication alive across retries;
5. return to network acquisition after a failed or completed session.

The generated initramfs `/init` is only a mount-and-exec handoff. It does not choose target disks, parse handoff state, run lifecycle loops, or fall back to a shell.

## Target operation

The active target operation uses the existing typed `WriteBootImage` action. The image is the verified Portal rescue image produced by the image builder. The operator hashes it locally, inventories the target, and sends the target identity, image length, and digest. The rescue endpoint rechecks the target immediately before writing, verifies the stream, flushes the disk, and reports completion.

`Reboot` is explicit and follows the completed image write. The target disk must be booted without the USB for the NVMe proof; the second Portal session and Ping are the acceptance signal.

The current acceptance boundary is USB boot, automatic board/tunnel negotiation, Portal image write, reboot, and Portal reconnect from the target disk. Void handoff, partitioned Void installation, and first-boot callbacks are later work.

## Build and test boundaries

The private rescue-image repository owns the image builder and PowerShell USB writer. This repository owns the shared runtime contract and host-side transport proof; it does not package or write boot media.
