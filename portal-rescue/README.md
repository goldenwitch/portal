# Portal rescue

The rescue image contains the musl Portal endpoint and one Rust PID 1 supervisor. The supervisor brings up every hardware network interface, publishes the board rendezvous, starts the endpoint, and retries until the desktop Portal connects.

Build the rescue binaries:

```sh
cargo build --release -p portal-desktop --target x86_64-unknown-linux-musl
cargo build --release -p portal-rescue --bins --target x86_64-unknown-linux-musl
```

Build and boot the QEMU image:

```sh
PORTAL_KERNEL=/path/to/vmlinuz \
./portal-rescue/run-network-qemu-proof.sh
```

The image builder embeds the verified composition, endpoint, supervisor, kernel, initramfs, and optional board certificate. Generated `/init` only mounts `/dev`, `/proc`, and `/sys`, emits the entry marker, and executes the Rust supervisor.

After boot, the desktop operator can write a Portal rescue image to the target disk and explicitly reboot it:

```powershell
cargo run -p portal-desktop -- operator `
    --board-certificate .\target\portal-desktop\board.der `
    --composition .\target\portal-composition `
    --boot-image .\target\portal-rescue-network-qemu\portal-rescue.img `
    --target-device /dev/nvme0n1 `
    --reboot
```

The operator checks the image digest and target inventory. The rescue endpoint rechecks the target immediately before writing, verifies the received length and digest, flushes the disk, returns the write receipt, and only then schedules reboot. Remove the USB before rebooting when the machine should boot the target disk.

Write the rescue image to a physical USB from elevated PowerShell:

```powershell
.\portal-rescue\write-portal-usb.ps1 `
    -DiskSerial 'USB_SERIAL' `
    -ImagePath .\target\portal-rescue-network-qemu\portal-rescue.img `
    -ExpectedSha256 (Get-FileHash .\target\portal-rescue-network-qemu\portal-rescue.img -Algorithm SHA256).Hash `
    -WriteImage
```

The USB writer checks the serial, image hash, disk role, readback hash, and read-only restoration. It is the only physical-media writer. The QEMU runner is test infrastructure; the Rust supervisor is the rescue runtime owner.

The Portal-to-NVMe proof is `run-wsl-admin-workflow-proof.sh`. It boots the rescue image with a separate target drive, writes the same image through the authenticated session, reboots, boots the target drive without the rescue image, and completes a fresh Portal Ping.
