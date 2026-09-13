# Portal rescue bootstrap

This package is the first target adapter for the rescue side. It depends only on `portal`, carries the standard 16-endpoint board profile, posts and reads a board rendezvous through the public transport traits, and advances the shared lifecycle through wake negotiation, tunnel handshake, and the compiled rescue protocol hint.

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

The runner writes serial output to `portal-rescue.img.serial.log`, prints it after QEMU exits, and requires `PORTAL_BOOT_PROOF=ok`. The initramfs prints that marker after the kernel and GRUB path have launched `portal-rescue`, then powers the guest off. This proves the firmware, partition, boot, and userspace launch units; the rescue binary still uses its deterministic in-memory board fixture until the target network adapter is added.