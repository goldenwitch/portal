# Portal desktop

`portal-desktop` provides the board service, rescue endpoint adapter, and operator.

Run a local tunnel proof:

```powershell
cargo run -p portal-desktop -- board
cargo run -p portal-desktop -- endpoint
cargo run -p portal-desktop -- operator
```

The operator reconstructs the board wake, establishes the authenticated QUIC/HTTP/3 session, and sends Ping.

Collect fixed read-only evidence:

```powershell
cargo run -p portal-desktop -- operator `
    --board-certificate .\target\portal-desktop\board.der `
    --composition .\target\portal-composition `
    --evidence-output .\target\rescue-evidence.tsv
```

Write a verified Portal rescue image from the private rescue-image repository to the target disk and reboot:

```powershell
cargo run -p portal-desktop -- operator `
    --board-certificate .\target\portal-desktop\board.der `
    --composition .\target\portal-composition `
    --boot-image .\path\to\portal-rescue\target\portal\portal.img `
    --target-device /dev/nvme0n1 `
    --reboot
```

The operator hashes the image and requests target inventory. The rescue endpoint revalidates model, serial, capacity, mounted children, holders, whole-disk shape, image length, and digest before writing. It flushes the disk, returns the write receipt, and handles reboot as a separate action.

The target-disk proof boots the written image without the rescue USB and completes a fresh Ping. Partitioned Void installation and first-boot handoff are deferred.
