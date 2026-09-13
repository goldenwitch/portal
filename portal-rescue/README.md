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

## QEMU boot proof

WSL can build and boot a real GPT disk image with a FAT32 EFI System Partition, the installed Ubuntu guest kernel, BusyBox initramfs, GRUB EFI loader, and musl Portal binary:

```sh
./portal-rescue/build-qemu-image.sh
./portal-rescue/run-qemu.sh
```

The runner writes serial output to `portal-rescue.img.serial.log`, prints it after QEMU exits, and requires `PORTAL_BOOT_PROOF=ok`. The initramfs prints that marker after the kernel and GRUB path have launched `portal-rescue`, then powers the guest off. This proves the firmware, partition, boot, and userspace launch units. The separate `portal-rescue-endpoint` binary is the networked musl entrypoint used by the rescue-to-desktop proof above.