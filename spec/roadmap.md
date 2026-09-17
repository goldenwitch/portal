# Portal roadmap

The boot-image implementation for this deployment roadmap lives in the private [portal-rescue repository](https://github.com/goldenwitch/portal-rescue). This document keeps the product sequence visible beside the shared Portal contract.

The current roadmap has three sequential operations:

1. **USB boot and tunnel**

   Build a GRUB rescue image. On boot, `/init` hands directly to one Rust supervisor. The supervisor brings up networking, publishes the board rendezvous, starts the endpoint, retries failed sessions, and keeps the machine available until the desktop Portal connects.

2. **Portal image write**

   Use the existing authenticated `WriteBootImage` action to send the verified Portal rescue image to the selected target disk. Inventory and revalidate the target, verify the stream length and SHA-256, flush the disk, and report completion.

3. **NVMe reboot**

   Send the explicit reboot action after the write receipt. Boot the target disk without the USB and establish a new Portal session through the board. The second Portal Ping is the acceptance signal.

Void installation and handoff are outside this roadmap.
