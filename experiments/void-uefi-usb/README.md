# Archived Void UEFI USB workflow

Status: archived reference. This subtree preserves the manual Void live-USB experiment that preceded the point-to-point rescue tunnel work.

## Purpose

The workflow builds a UEFI-bootable USB adapter from Windows PowerShell and WSL. It boots a Void Linux live environment, keeps writable userspace data on a separate partition, collects troubleshooting evidence, and can hand off to `void-installer` for an onboard installation.

It is a local boot and diagnostics workflow. It does not implement a remote transport, a rescue daemon, or a network protocol.

## Contents

| Path | Role |
| --- | --- |
| `make-void-uefi-usb.ps1` | Creates the GPT layout, builds a standalone GRUB EFI launcher, copies the live kernel and setup tools, and verifies the image partition. |
| `write-void-usb.ps1` | Raw-writes a verified image prefix to a selected USB disk without creating the adapter layout. |
| `void-uefi-grub.cfg` | Provides safe-graphics and normal-graphics Void live boot entries. |
| `void-bootstrap.sh` | Mounts writable userspace, runs diagnostics, and prints the onboard-install helper. |
| `void-userspace-setup.sh` | Mounts the `VOID_DATA` filesystem at `/mnt/void-data`. |
| `void-diagnostics.sh` | Writes a timestamped boot and graphics report to the writable partition. |
| `void-install-onboard.sh` | Validates a non-removable whole-disk target and launches `void-installer` after exact-path confirmation. |
| `void-downloads/` | Release checksums and the checksum signature. The large Void image is fetched on demand and is not kept in the workspace. |

## Inputs

The checked-in checksum list identifies the x86_64 live images for the pinned release:

```text
void-live-x86_64-20250202-base.iso
SHA256 0f7439f500740f62dd18972cae448cec7d8a85032c7eb8f1bf946100d9a92161

void-live-x86_64-20250202-xfce.iso
SHA256 40ff378e6cbc74680b30eb0af0003af0abc750b2589f18d4733f9f30bcc79d5b
```

Void does not publish a raw x86_64 disk image in this release directory. The live ISO is the bootable image; the ROOTFS tarball is not a boot image. Fetch the selected ISO from the official mirror only when preparing an artifact or sending it through the Portal instruction channel:

```powershell
$voidImage = Join-Path $env:TEMP 'void-live-x86_64-20250202-base.iso'
Invoke-WebRequest `
    -Uri 'https://repo-default.voidlinux.org/live/current/void-live-x86_64-20250202-base.iso' `
    -OutFile $voidImage
(Get-FileHash $voidImage -Algorithm SHA256).Hash.ToLowerInvariant()
```

The expected digest must match `sha256sum.txt` before the image is written to any disk. Do not add the downloaded image to this workspace.

Before writing media, verify `sha256sum.sig` and `sha256sum.txt` with a trusted Void release key, then compare the image hash with the signed checksum list. The scripts also require the expected hash as an explicit argument.

From PowerShell, the verification sequence is:

```powershell
gpg --verify .\void-downloads\sha256sum.sig .\void-downloads\sha256sum.txt
    (Get-FileHash $voidImage -Algorithm SHA256).Hash
```

## Build workflow

Run PowerShell as Administrator. Identify the exact USB disk by serial number before using either writer:

```powershell
Get-Disk |
    Where-Object BusType -eq 'USB' |
    Format-Table Number,SerialNumber,FriendlyName,Size
```

For the full UEFI adapter, run from this directory:

```powershell
.\make-void-uefi-usb.ps1 `
    -DiskSerial '<exact USB serial>' `
    -ImagePath $voidImage `
    -ExpectedSha256 '0f7439f500740f62dd18972cae448cec7d8a85032c7eb8f1bf946100d9a92161'
```

The script disables Windows automount, takes the disk offline, attaches it to WSL, and refuses ambiguous disk identity or mounted child devices. It creates:

- `VOID_EFI`, a FAT32 EFI System Partition with the fallback `EFI/BOOT/BOOTX64.EFI` launcher;
- `VOID_LIVE`, a partition containing the verified Void live image;
- `VOID_DATA`, an ext4 partition for writable setup state and reports.

It validates the source filesystem label and boot files, flushes the disk, hashes the written image partition, then leaves the USB read-only and offline. Treat the selected disk as disposable: the operation replaces its partition table.

For the simpler raw-image experiment, use `write-void-usb.ps1` with the same disk identity and hash arguments. It writes the image directly to the selected whole disk and does not create `VOID_DATA` or the adapter-specific EFI layout.

## Boot and diagnostics workflow

1. Boot the USB in UEFI mode.
2. Select `Void Linux live installer (safe graphics)` first when graphics hardware is uncertain; the normal entry omits `nomodeset`.
3. In the live environment, run `/setup/void-bootstrap.sh` as root.
4. The bootstrap mounts `VOID_DATA` at `/mnt/void-data` and runs the diagnostics collector.
5. Read the report under `/mnt/void-data/troubleshooting/boot-<UTC timestamp>.txt`.
6. For an onboard installation, review the disk list and run `/setup/void-install-onboard.sh /dev/<whole-disk>`. The helper rejects removable, mounted, active-swap, and held devices and requires the exact path to be typed again.

The data partition is writable, but the live image and EFI contents are treated as immutable inputs. The scripts do not provide remote access or preserve a network session across reboot.

## Known limits

- The tested artifact is an x86_64 Void XFCE live ISO dated 2025-02-02.
- Building requires Windows Administrator access, WSL, and Linux tools including `sgdisk`, `grub-mkstandalone`, `grub-file`, filesystem utilities, and block-device tools.
- Physical boot, firmware behavior, and the onboard installer remain hardware-dependent manual checks.
- This workflow has no protocol or threat model for remote rescue. The new design is documented under [`spec/`](../../spec/README.md).