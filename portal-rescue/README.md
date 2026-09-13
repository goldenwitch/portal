# Portal rescue bootstrap

This package contains the rescue target adapters. The self-test binary exercises the core `portal` boundary; `portal-rescue-endpoint` reuses the QUIC/HTTP/3 adapter, loads the frozen composition, and carries its authenticated channel across the standard 16-endpoint board profile.

Run the host harness from the repository root:

```powershell
cargo run -p portal-rescue
```

Verify the rescue library and target harness for musl:

```powershell
rustup target add x86_64-unknown-linux-musl
cargo build -p portal --target x86_64-unknown-linux-musl
cargo check -p portal-rescue --target x86_64-unknown-linux-musl
```

The target standard library is sufficient for the library build and harness check. A runnable musl binary needs an ELF musl linker supplied by the build environment.

## Musl rescue to desktop proof

The real rescue entrypoint reuses the desktop QUIC/HTTP/3 adapter and consumes the same frozen composition as the operator:

```sh
cargo build --release -p portal-desktop --target x86_64-unknown-linux-musl
cargo build --release -p portal-rescue --bin portal-rescue-endpoint --target x86_64-unknown-linux-musl
./portal-rescue/run-musl-desktop-proof.sh
```

The proof starts the anonymous board, waits for the rescue publisher's complete chunk round, starts the musl rescue endpoint, and launches the musl desktop operator. The operator attempts every board endpoint, reconstructs all authenticated chunks, requires three continuous rounds, and then completes the direct Ping exchange. Logs remain under `/tmp/portal-musl-proof` in WSL.

## Networked QEMU boot proof

The next boot proof starts a real musl board service, mints a composition with 16 known server entries pointing at the QEMU host gateway, embeds the board certificate and composition into the initramfs, brings up DHCP, and launches the networked rescue endpoint:

```sh
cargo build --release -p portal-desktop --target x86_64-unknown-linux-musl
cargo build --release -p portal-rescue --bin portal-rescue-endpoint --target x86_64-unknown-linux-musl
./portal-rescue/run-network-qemu-proof.sh
```

This proof requires `PORTAL_NETWORK_READY=1` and `PORTAL_NETWORK_BOOT_PROOF=ok` in the saved serial log. The board remains opaque; the composition and endpoint binary own channel decryption and tunnel behavior.

The rescue listener and rendezvous address are separate. The networked initramfs binds the endpoint on `0.0.0.0:4545`, records the DHCP lease, and announces `<lease-ip>:4545` to the operator. The musl entrypoint also accepts an optional final `--announce ADDRESS` argument for an explicit reachable address; without it, desktop proofs retain their bind address as the announcement.

## Boot tree

The first boot boundary is a non-destructive UEFI tree packager. It places the GRUB fallback loader, menu, selected kernel and initramfs, and the musl rescue binary into one staged tree and writes SHA-256 entries to `manifest.json`:

```powershell
.\portal-rescue\package-rescue.ps1 `
	-KernelPath .\vmlinuz `
	-InitramfsPath .\initramfs `
	-GrubEfiPath .\BOOTX64.EFI `
	-PortalBinaryPath .\target\x86_64-unknown-linux-musl\release\portal-rescue `
	-OutputDirectory .\target\portal-rescue-tree
```

The staged tree uses `EFI/BOOT/BOOTX64.EFI` as the firmware fallback path and `/boot/grub/grub.cfg` as the GRUB menu. The selected initramfs remains responsible for launching `/portal/portal-rescue` after it has brought up the rescue userspace. Physical disk selection and writing remain outside this packager.

## Physical USB test

The physical writer is deliberately separate from image construction. First run its default preflight; it does not write anything:

```powershell
.\portal-rescue\write-portal-usb.ps1 `
	-DiskSerial 'USB_SERIAL' `
	-ImagePath .\target\portal-rescue-cloudflare-qemu\portal-rescue.img `
	-ExpectedSha256 (Get-FileHash .\target\portal-rescue-cloudflare-qemu\portal-rescue.img -Algorithm SHA256).Hash
```

The preflight requires a unique USB disk serial, confirms the image hash, rejects system and boot disks, and checks image size. Writing additionally requires an elevated PowerShell session, `-WriteImage`, and the exact typed confirmation naming the disk number and serial:

```powershell
.\portal-rescue\write-portal-usb.ps1 `
	-DiskSerial 'USB_SERIAL' `
	-ImagePath .\target\portal-rescue-cloudflare-qemu\portal-rescue.img `
	-ExpectedSha256 (Get-FileHash .\target\portal-rescue-cloudflare-qemu\portal-rescue.img -Algorithm SHA256).Hash `
	-WriteImage
```

The writer removes mounted drive paths, takes the selected USB offline, writes the complete image, flushes it, re-reads the written byte range, verifies SHA-256, sets the disk read-only and verifies that state, then brings it online. CI never invokes this script.

Build the image-only artifact used by the USB preflight without starting QEMU:

```sh
PORTAL_BOARD_HOST=portal-board.portal-board-worker.workers.dev \
./portal-rescue/build-cloudflare-usb-image.sh \
	./target/portal-rescue-usb-bdf7309
```

For a networked rescue image, use `run-network-qemu-proof.sh` as the image builder. It selects `portal-rescue-endpoint`, embeds the composition and board certificate, and supplies the board address through the initramfs configuration. The default `build-qemu-image.sh` path remains the bounded self-test image.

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
./portal-rescue/build-qemu-image.sh
./portal-rescue/run-qemu.sh
```

The runner writes serial output to `portal-rescue.img.serial.log`, prints it after QEMU exits, and requires `PORTAL_BOOT_PROOF=ok`. The initramfs prints that marker after the kernel and GRUB path have launched `portal-rescue`, then powers the guest off. This proves the firmware, partition, boot, and userspace launch units. The separate `portal-rescue-endpoint` binary is the networked musl entrypoint used by the rescue-to-desktop proof above.