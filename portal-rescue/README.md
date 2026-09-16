# Portal rescue bootstrap

This package contains the rescue target adapter and its Rust PID 1 supervisor. `portal-rescue-endpoint` reuses the desktop QUIC/HTTP/3 path, verifies the frozen composition, and carries its authenticated full-packet replicas across the standard 16-endpoint board profile; `portal-rescue-supervisor` owns the boot lifecycle around it.

Verify the rescue library and target harness for musl:

```powershell
rustup target add x86_64-unknown-linux-musl
cargo build -p portal --target x86_64-unknown-linux-musl
cargo check -p portal-rescue --bins --target x86_64-unknown-linux-musl
```

The target standard library is sufficient for the library build and harness check. A runnable musl binary needs an ELF musl linker supplied by the build environment.

## Minimal QEMU kernel experiment

The normal image builder accepts `PORTAL_KERNEL` and currently defaults to the broad Ubuntu kernel available in WSL. For faster QEMU iteration, build the pinned minimal kernel profile:

```sh
./portal-rescue/build-minimal-kernel.sh
PORTAL_KERNEL=target/portal-kernel-minimal/vmlinuz \
./portal-rescue/run-network-qemu-proof.sh
```

This profile is QEMU-first. It builds the console, initramfs, virtio network, common Ethernet, USB HID, IPv4/IPv6, and common USB Ethernet drivers into the kernel. The physical USB recipe uses this custom kernel and embeds decompressed `rtl_nic` firmware from the WSL firmware package, so Realtek NIC probe failures remain visible and recoverable on the target. Source and build caches default to WSL's `/tmp` filesystem because compiling Linux under `/mnt/d` is substantially slower.

## Native WSL execution

Run Cargo or a rescue proof through the native WSL mirror to keep source reads and build artifacts off `/mnt/d`:

```sh
./portal-rescue/run-wsl-native.sh cargo test --workspace
./portal-rescue/run-wsl-native.sh sh portal-rescue/run-network-qemu-proof.sh
```

The wrapper synchronizes the Rust and rescue source into `$HOME/src/linuximage`, excludes `.git`, generated `target` artifacts, archived experiments, and the deployed Worker tree, and executes the requested command there. Set `PORTAL_WSL_ROOT` to choose another native WSL path. The Windows workspace remains the source of truth; do not commit from the mirror.

## WSL evidence proof

Prove the first read-only target evidence path in WSL before building a musl/QEMU rescue image:

```sh
./portal-rescue/run-wsl-native.sh \
	 sh portal-rescue/run-wsl-evidence-proof.sh
```

The proof mints a local composition, starts the board and GNU/Linux rescue endpoint, requests evidence through the authenticated Portal session, and writes a structured report under `/tmp/portal-evidence-proof/evidence.tsv`. It asserts kernel, storage, network, PCI, USB, and graphics summary rows. The WSL report is the first artifact to inspect when adjusting the custom kernel or initramfs.

For a physical or other long-running wake wait, use the supervised operator runner:

```sh
./portal-rescue/supervise-operator.sh \
	/tmp/portal-final/target/x86_64-unknown-linux-musl/release/portal-desktop \
	target/portal-usb-composition-final \
	/tmp/portal-final-supervisor
```

The runner keeps the operator alive without a wall-clock timeout, writes operator output to `operator.log`, updates an atomic `heartbeat` with phase and timing, and writes an atomic `checkpoint` on completion, failure, or cancellation.

## Musl rescue to desktop proof

The real rescue entrypoint reuses the desktop QUIC/HTTP/3 adapter and consumes the same frozen composition as the operator:

```sh
cargo build --release -p portal-desktop --target x86_64-unknown-linux-musl
cargo build --release -p portal-rescue --bins --target x86_64-unknown-linux-musl
./portal-rescue/run-musl-desktop-proof.sh
```

The proof starts the anonymous board, waits for the rescue publisher's replica quorum, starts the musl rescue endpoint, and launches the musl desktop operator. The operator attempts every board endpoint concurrently, accepts the configured authenticated replica quorum, requires three continuous rounds, and then completes the direct Ping exchange. Logs remain under `/tmp/portal-musl-proof` in WSL.

## Portal instruction channel

The rescue endpoint is the agent on the booted PC. After the board wake, tunnel authorization, and wake-time agreement, the desktop operator can send typed instructions over the authenticated HTTP/3 session. `WriteBootImage` below is a historical raw-image experiment; the production physical mutation starts with `PartitionTarget` and direct partition provisioning.

Fetch the official pinned Void x86_64 live image only when needed:

```powershell
.\portal-rescue\fetch-void-image.ps1 `
	-Flavor base `
	-OutputDirectory (Join-Path $env:TEMP 'portal-void')
$voidImage = Join-Path $env:TEMP 'portal-void\void-live-x86_64-20250202-base.iso'
```

For the historical raw-image fixture, run the desktop operator with a rescue-side whole-disk path:

```powershell
cargo run -p portal-desktop -- operator `
	--board-certificate .\target\portal-desktop\board.der `
	--composition .\target\portal-composition `
	--boot-image $voidImage `
	--target-device /dev/nvme0n1
```

The operator hashes the image before opening the action window. The rescue endpoint validates the target as a non-removable whole disk with no mounted children or active holders, streams the image, verifies the byte count and SHA-256, flushes the device, and reports completion. The Void live ISO is used as a raw boot image; this path does not invoke `void-installer`.

For the production physical workflow, use the typed partition action instead:

```powershell
cargo run -p portal-desktop -- operator `
	--board-certificate .\target\portal-desktop\board.der `
	--composition .\target\portal-composition `
	--partition-target /dev/nvme0n1
```

This revalidates the exact inventoried target immediately before writing the
Rust-owned GPT layout. It does not stream a raw whole-disk Void ISO.

The rescue USB stays alive after boot. It waits 120 seconds by default for a DHCP lease, emits `PORTAL_NETWORK_TIMEOUT=1` and `PORTAL_NETWORK_RETRY=1`, then starts a fresh bounded acquisition window; set `PORTAL_NETWORK_WAIT_SECONDS` while building an image to choose another finite window. Each endpoint instance then waits 60 seconds by default for an accepted tunnel, emits `PORTAL_RESCUE_ACCEPT_TIMEOUT=1`, and restarts its wake publisher; set `PORTAL_RESCUE_ACCEPT_WAIT_SECONDS` for another finite window. Board publication heads have five-second request deadlines and each replica round has a fifteen-second quorum deadline, so unavailable board paths retry instead of holding rescue startup indefinitely. Only the explicit QEMU proof-only modes power off by design.

The normal physical workflow therefore has no deadline that ejects the operator: plug in the USB, leave the rescue box running, and start or restart the desktop Portal when ready. The timeout values bound individual waits and make recovery visible; they do not terminate the production rescue appliance.

The supervisor contract can be exercised without booting a guest:

```sh
cargo test -p portal-rescue --test supervisor_boot
```

These integration tests use an in-memory journal to assert idempotent lifecycle transitions, waitable status changes, network and endpoint retry events, accepted-session restart, proof-only poweroff, and failure journaling.

## Networked QEMU boot proof

The next boot proof starts a real musl board service, mints a composition with 16 known server entries pointing at the QEMU host gateway, embeds the board certificate and composition into the initramfs, and lets the Rust supervisor bring up DHCP before launching the networked rescue endpoint:

```sh
cargo build --release -p portal-desktop --target x86_64-unknown-linux-musl
cargo build --release -p portal-rescue --bins --target x86_64-unknown-linux-musl
./portal-rescue/run-network-qemu-proof.sh
```

The QEMU runner treats the serial stream as a sequence of promises rather than a single opaque exit status. The network proof fulfills `PORTAL_INITRAMFS_READY=1`, `PORTAL_NETWORK_READY=1`, `PORTAL_ENDPOINT_READY=1`, `PORTAL_NETWORK_BOOT_PROOF=ok`, and `PORTAL_BOOT_PROOF=ok`; on failure it reports the pending promises alongside the serial history. The board remains opaque; the composition and endpoint binary own channel decryption and tunnel behavior.

To exercise the pending-promise failure contract against an existing image:

```sh
./portal-rescue/test-qemu-promises.sh \
	target/portal-rescue-network-qemu/portal-rescue.img
```

The rescue listener and rendezvous address are separate. The networked initramfs binds the endpoint on `0.0.0.0:4545`, records the DHCP lease, and announces `<lease-ip>:4545` to the operator. The musl entrypoint accepts an optional final `--announce ADDRESS` argument for an explicit reachable address.

## Boot tree

The first boot boundary is a non-destructive UEFI tree packager. It places the GRUB fallback loader, menu, selected kernel and initramfs, and the musl rescue binaries into one staged tree and writes SHA-256 entries to `manifest.json`:

```powershell
.\portal-rescue\package-rescue.ps1 `
	-KernelPath .\vmlinuz `
	-InitramfsPath .\initramfs `
	-GrubEfiPath .\BOOTX64.EFI `
	-PortalBinaryPath .\target\x86_64-unknown-linux-musl\release\portal-rescue-endpoint `
	-SupervisorBinaryPath .\target\x86_64-unknown-linux-musl\release\portal-rescue-supervisor `
	-OutputDirectory .\target\portal-rescue-tree
```

The staged tree uses `EFI/BOOT/BOOTX64.EFI` as the firmware fallback path and `/boot/grub/grub.cfg` as the GRUB menu. The selected initramfs mounts the rescue userspace and hands PID 1 to `/portal/portal-rescue-supervisor`; the supervisor owns network acquisition, endpoint retries, and proof-mode shutdown. Physical disk selection and writing remain outside this packager.

## Physical USB test

The physical writer is deliberately separate from image construction. First run its default preflight; it does not write anything:

```powershell
.\portal-rescue\write-portal-usb.ps1 `
	-DiskSerial 'USB_SERIAL' `
	-ImagePath .\target\portal-rescue-cloudflare-qemu\portal-rescue.img `
	-ExpectedSha256 (Get-FileHash .\target\portal-rescue-cloudflare-qemu\portal-rescue.img -Algorithm SHA256).Hash
```

The preflight requires a unique USB disk serial, confirms the image hash, rejects system and boot disks, and checks image size. Writing additionally requires an elevated PowerShell session and the explicit `-WriteImage` switch. The writer does not add a second interactive confirmation; disk identity, image hash, readback hash, and read-only restoration are the write guards:

```powershell
.\portal-rescue\write-portal-usb.ps1 `
	-DiskSerial 'USB_SERIAL' `
	-ImagePath .\target\portal-rescue-cloudflare-qemu\portal-rescue.img `
	-ExpectedSha256 (Get-FileHash .\target\portal-rescue-cloudflare-qemu\portal-rescue.img -Algorithm SHA256).Hash `
	-WriteImage
```

The writer removes mounted drive paths, takes the selected USB offline, writes the complete image, flushes it, re-reads the written byte range, verifies SHA-256, sets the disk read-only and verifies that state, then brings it online. CI never invokes this script.

The Cloudflare USB builder writes `artifact-manifest.txt` beside the image. It records the source revision, image/composition/kernel/config hashes, and the Realtek firmware inventory hash used for that artifact.

Build the image-only artifact used by the USB preflight without starting QEMU:

```sh
PORTAL_BOARD_HOST=portal-board.portal-board-worker.workers.dev \
./portal-rescue/build-cloudflare-usb-image.sh \
	./target/portal-rescue-usb-bdf7309
```

For a rescue image, use `run-network-qemu-proof.sh` as the image builder. It selects `portal-rescue-supervisor` and `portal-rescue-endpoint`, embeds the composition and optional board certificate, and takes all board addresses and quorum from the verified composition.

## Cloudflare board deployment

The deployable anonymous board service lives in `cloudflare/portal-board-worker`. It exposes 16 Durable Object identities behind one Worker URL and stores only opaque bytes:

```sh
cd cloudflare/portal-board-worker
npm install
npm run check
npx wrangler deploy
```

After deployment, mint the composition with 16 entries using the Worker hostname at port `443`, for example `portal-board.example.workers.dev:443` and server name `portal-board.example.workers.dev`. The Rust client uses public CA validation for this composition when no local board certificate is provided.

Run the public-board QEMU proof after the Worker hostname is live:

```sh
PORTAL_BOARD_HOST=portal-board.example.workers.dev ./portal-rescue/run-cloudflare-qemu-proof.sh
```

Run the full Cloudflare board-to-rescue-to-desktop proof with the guest tunnel forwarded to the host:

```sh
PORTAL_BOARD_HOST=portal-board.example.workers.dev ./portal-rescue/run-cloudflare-desktop-proof.sh
```

## QEMU boot proof

WSL can build and boot a real GPT disk image with a FAT32 EFI System Partition, the installed Ubuntu guest kernel, BusyBox initramfs, GRUB EFI loader, and musl Portal binary:

```sh
./portal-rescue/run-network-qemu-proof.sh
```

The runner writes serial output to `portal-rescue.img.serial.log`, prints it after QEMU exits, and requires `PORTAL_BOOT_PROOF=ok`. The supervisor prints that marker after the kernel, GRUB, network, and endpoint path are ready, then the proof mode powers the guest off. This proves the firmware, partition, boot, and userspace launch units.

## Portal-managed target image (QEMU artifact)

The raw Void ISO is an input payload for the target-image experiment, not the final disk layout. Build a QEMU-only composed GPT target with a Portal ESP, a Portal recovery journal partition, and a Void payload partition:

```sh
PORTAL_KERNEL=/mnt/d/git/linuximage/target/portal-kernel-minimal-admin/vmlinuz \
PORTAL_VOID_IMAGE=/mnt/d/git/linuximage/target/portal-void/void-live-x86_64-20250202-base.iso \
PORTAL_COMPOSITION=/tmp/target-handoff-proof/composition/guest \
PORTAL_BOARD_CERTIFICATE=/tmp/target-handoff-proof/board.der \
./portal-rescue/build-target-image.sh /tmp/target-handoff-proof/target-image
```

The target image owns `PORTAL-ESP`, `PORTAL-RECOVERY`, and `VOID` partitions. Its default boot path is disk-local Portal recovery. The initial proof runs QEMU with only this target image attached, reconnects through the existing board, and completes Ping; physical NVMe repartitioning remains behind the QEMU power-cycle and Void first-boot proofs.

```sh
PORTAL_KERNEL=/mnt/d/git/linuximage/target/portal-kernel-minimal-admin/vmlinuz \
PORTAL_VOID_IMAGE=/mnt/d/git/linuximage/target/portal-void/void-live-x86_64-20250202-base.iso \
./portal-rescue/run-target-handoff-qemu-proof.sh
```

## Installed Void first-boot proof

The current target workflow replaces the raw `VOID` payload with an installed
Void root that carries the Portal agent as an offline XBPS package. The host
side package decisions are owned by `portal-target`; the shell scripts only
adapt arguments to filesystem, partition, and QEMU tools.

The workflow has two layers. PowerShell/WSL copies the source into the native
Debian mirror; the Linux runner owns the proof phases and keeps all artifacts
under one work directory:

```sh
wsl -d Debian -- sh /mnt/d/git/linuximage/portal-rescue/run-wsl-native.sh \
	 sh portal-rescue/run-installed-void-callback-qemu-proof.sh
```

The runner performs these phases in order:

1. Build the current GNU and musl Portal binaries unless
	`PORTAL_BUILD_BINARIES=0` is set.
2. Start the local board and mint/verify paired 16-endpoint guest/operator
	compositions with the same channel identity and namespace-specific board
	addresses.
3. Build the offline agent repository through `portal-target package-agent`.
4. Compose `PORTAL-ESP`, `PORTAL-RECOVERY`, and an ext4 `VOID` root, installing
	`portal-agent` from the local repository and recording `void-handoff-armed`.
5. Boot the target with the external USB absent, run the one-shot desktop
	operator's typed completion action, and assert `Welcome to Void!`, runit
	stage 1, the authenticated completion response, and
	`PORTAL-RECOVERY/handoff.journal` reaching `state=complete`.

The default inputs target the Debian-native mirror and the D: drive Void ISO.
Override `PORTAL_VOID_IMAGE`, `PORTAL_KERNEL`, `PORTAL_TARGET_IMAGE_SIZE`,
`PORTAL_QEMU_MEMORY`, or `PORTAL_INSTALLED_VOID_WORK` when testing another
artifact. The runner's logs and target image are reported at the end of the
single work directory. While package, image, and QEMU phases run, it emits a
bounded `portal_heartbeat` with elapsed time, process IDs, log sizes, and the
latest captured line; adjust `PORTAL_HEARTBEAT_SECONDS` for a different cadence.
This proof does not repartition the physical NVMe.