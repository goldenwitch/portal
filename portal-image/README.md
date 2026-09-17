# Portal image

This directory owns the canonical rescue image. It packages the Rust rescue endpoint and PID 1 supervisor with the selected kernel, initramfs, GRUB configuration, and verified Portal composition.

The default artifact is `target/portal/portal.img`. The same whole-disk image is the input for physical USB writing and the authenticated `WriteBootImage` action. The image does not contain a Void payload or a second rescue lifecycle.

Inputs are supplied by the build environment:

- `portal-rescue-endpoint` and `portal-rescue-supervisor` built for `x86_64-unknown-linux-musl`;
- a readable rescue kernel;
- a verified composition directory containing `composition.json` and `composition.sha256`;
- a statically linked BusyBox and the Linux EFI image tools.

Build it from the repository root on Linux or WSL:

```sh
PORTAL_BINARY=/path/to/portal-rescue-endpoint \
PORTAL_SUPERVISOR_BINARY=/path/to/portal-rescue-supervisor \
PORTAL_KERNEL=/path/to/vmlinuz \
PORTAL_COMPOSITION=/path/to/composition \
sh ./portal-image/build.sh
```

The generated `/init` only mounts `/dev`, `/proc`, and `/sys`, then executes `portal-rescue-supervisor`. Runtime lifecycle policy belongs to the Rust supervisor in `portal-rescue`; this object only assembles the boot artifact.

The Linux packaging-contract test builds the actual musl rescue binaries, assembles a temporary image, extracts the initramfs and EFI partition, and verifies the supervisor handoff, composition, boot files, and checksums:

```sh
cargo test -p portal-image --test package_contract -- --nocapture
```

The test requires the image-packaging tools listed above and loop-device access.