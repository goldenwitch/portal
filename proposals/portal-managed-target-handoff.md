# Portal-Managed Target Handoff

Status: agreed design direction

## Problem

A raw Void hybrid ISO can boot after a whole-disk write, but it cannot carry the Portal recovery control plane across reboot. If firmware chooses the internal disk, the USB Portal session disappears and no target-local Portal code remains to continue the workflow.

The target therefore needs a durable Portal recovery plane beside the Void payload. The first target reboot must be Portal-to-Portal. Void is handed off only after the disk-local recovery instance reconnects and verifies the durable state.

## Target Layout

The target is a GPT disk with stable partition ownership:

1. `PORTAL-ESP`: FAT32 EFI System Partition, sized for the Portal bootloader, kernel, initramfs, and boot configuration.
2. `PORTAL-RECOVERY`: a small recovery partition carrying the durable handoff journal, Portal recovery metadata, and room for recovery assets that do not belong in the ESP.
3. `VOID`: the Void payload or installed Void filesystem, consuming the remaining target capacity.

The exact sizes are an implementation decision constrained by the QEMU artifact and the target geometry. The layout manifest is authoritative; no action may infer ownership from incidental partition numbers alone.

The current raw Void ISO remains an input payload for the composed target artifact. It is not the final physical-disk format.

## Boot Ownership

Portal owns the default target boot path until Void reports first boot completion:

```text
USB Portal rescue
  -> revalidate the exact target
  -> partition the target
  -> flash and verify the Portal-managed installed-Void image
  -> reboot
  -> disk-local Portal recovery reconnects
  -> explicit Void handoff
  -> Void first-boot agent reports completion
  -> journal complete
```

The USB remains an independent fallback. A target-local recovery boot must not require the USB to remain inserted.

A missing or failed Void completion callback leaves the target in Portal recovery on the next boot. No timeout is used to infer distributed failure; the durable journal and boot state determine the next action.

## Durable Journal

The journal is execution state, not a new cryptographic authorization layer. Existing authenticated Portal actions remain the command authority.

Required states:

- `prepared`: layout and payload identity are selected.
- `written`: declared payload bytes have been written.
- `verified`: partition contents and recorded digests have been checked.
- `recovery-booted`: disk-local Portal recovery has started for this generation.
- `void-handoff-armed`: recovery has explicitly armed the Void boot.
- `void-first-boot`: Void has started and the first-boot agent is active.
- `complete`: first-boot work and callback have completed.
- `failed`: recovery requires operator review or a retry action.

Journal records should include layout identity, target identity, payload identity, boot generation, and the last completed state transition. Writes must be atomic at the journal boundary and recoverable after power loss.

## Action Surface

The current whole-disk `WriteBootImage` action remains useful for the raw-image experiment but is not the production handoff boundary. The physical workflow needs only these visible steps:

- revalidate the exact target immediately before each destructive action;
- partition the target as `PORTAL-ESP`, `PORTAL-RECOVERY`, and `VOID`;
- flash and verify the Portal-managed installed-Void image;
- reboot into disk-local Portal recovery;
- explicitly arm Void and require the completion callback.

These actions remain simple workflow operations. No additional transport timeout or cryptographic plan-token abstraction is introduced here.

## Proof Gates

Implementation proceeds in this order:

1. Build a composed GPT target image in QEMU.
2. Boot disk-local Portal recovery with the external USB absent.
3. Reconnect through the existing board and authenticated HTTP/3 session.
4. Power-cycle through prepared, verified, recovery-booted, and failed states.
5. Prove interrupted writes return to recovery.
6. Prove explicit Void handoff and the Void first-boot callback.
7. Only then repartition the physical NVMe.

The physical operation must verify target identity immediately before partitioning and immediately before image flash, then verify partition geometry, written contents, journal state, and disk-local recovery reconnect before any Void handoff is armed. The current physical NVMe is not modified by the QEMU implementation work.

## Measured QEMU Boundary

The composed target now has measured proof for:

- disk-local Portal recovery with no external USB drive;
- journal mount and `prepared` state reporting from `PORTAL-RECOVERY`;
- power-cycle and second authenticated Portal Ping;
- `failed` journal state persistence and recovery reconnect;
- explicit GRUB chainload into the Void payload partition;
- Void kernel/initramfs boot through runit stage 1 and `Welcome to Void!`.

The raw Void live ISO does not contain the Portal first-boot callback. The
selected payload boundary is an installed Void root that carries a Portal agent
as an offline XBPS package. `portal-target package-agent` owns extraction,
staging, package creation, repository indexing, and manifest/hash output; the
installed-target shell adapter owns only low-level filesystem and image tools.
The completion action is now typed and authenticated: the endpoint creates a
runtime marker only after returning the completion response, then the packaged
Rust `portal-target complete` command performs the strict atomic
`void-first-boot` to `complete` journal transition. The end-to-end QEMU proof
must observe the response and read `state=complete` from `PORTAL-RECOVERY`.
No physical repartitioning occurs until that callback path is proven.
