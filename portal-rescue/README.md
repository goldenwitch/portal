# Portal rescue

The rescue image contains the musl Portal endpoint and one Rust PID 1 supervisor. The supervisor brings up every hardware network interface, publishes the board rendezvous, starts the endpoint, and retries until the desktop Portal connects.

Build the rescue binaries:

```sh
cargo build --release -p portal-desktop --target x86_64-unknown-linux-musl
cargo build --release -p portal-rescue --bins --target x86_64-unknown-linux-musl
```

Assemble the rescue image from Linux or WSL:

```sh
PORTAL_BINARY=/path/to/portal-rescue-endpoint \
PORTAL_SUPERVISOR_BINARY=/path/to/portal-rescue-supervisor \
PORTAL_KERNEL=/path/to/vmlinuz \
PORTAL_COMPOSITION=/path/to/composition \
sh ./portal-image/build.sh
```

The image builder writes the canonical artifact to `target/portal/portal.img`. It embeds the verified composition, endpoint, supervisor, kernel, initramfs, and optional board certificate. Generated `/init` only mounts `/dev`, `/proc`, and `/sys`, emits the entry marker, and executes the Rust supervisor.

After boot, the desktop operator can write a Portal rescue image to the target disk and explicitly reboot it:

```powershell
cargo run -p portal-desktop -- operator `
    --board-certificate .\target\portal-desktop\board.der `
    --composition .\target\portal-composition `
    --boot-image .\target\portal\portal.img `
    --target-device /dev/nvme0n1 `
    --reboot
```

The operator checks the image digest and target inventory. The rescue endpoint rechecks the target immediately before writing, verifies the received length and digest, flushes the disk, returns the write receipt, and only then schedules reboot. Remove the USB before rebooting when the machine should boot the target disk.

Write the rescue image to a physical USB from elevated PowerShell:

```powershell
.\portal-rescue\write-portal-usb.ps1 `
    -DiskSerial 'USB_SERIAL' `
    -ImagePath .\target\portal\portal.img `
    -ExpectedSha256 (Get-FileHash .\target\portal\portal.img -Algorithm SHA256).Hash `
    -WriteImage
```

The USB writer checks the serial, image hash, disk role, readback hash, and read-only restoration. It is the only physical-media writer. The image builder is packaging infrastructure; the Rust supervisor is the rescue runtime owner.