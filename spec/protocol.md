# Portal protocol

This document defines the active rescue conversation. The board carries an authenticated wake and rendezvous. QUIC carries the direct tunnel, HTTP/3 carries the session, and the first application exchange is Ping.

## Active actions

The operator reaches the rescue endpoint through the board and tunnel, then may:

- collect the fixed read-only evidence report;
- send `WriteBootImage` with the target whole-disk path, byte length, and SHA-256 digest;
- send the separate explicit `Reboot` action after a verified image write.

The first image sent to the target is the verified Portal rescue image. The current workflow does not send a Void image or perform partitioned Void installation.

## Image write

The desktop hashes the local image and requests target inventory before opening the write stream. The request carries the target model, serial, capacity, image length, and digest.

The rescue endpoint is authoritative. Immediately before writing it rechecks the target identity and rejects partitions, removable disks, mounted children, active holders, and undersized targets. It writes the stream, flushes the disk, checks the received length and SHA-256, and returns the result.

A write never implies reboot. `Reboot` is a separate authenticated action. The endpoint sends and finishes the reboot response before invoking the local reboot command.

## Lifecycle

The rescue image starts one Rust supervisor as PID 1. It owns network acquisition, interface and DHCP supervision, route refresh, endpoint launch, endpoint retry, and the production lifecycle. Generated `/init` only mounts `/dev`, `/proc`, and `/sys`, emits the entry marker, and executes the supervisor.

The USB-to-NVMe acceptance sequence is:

```text
USB Portal rescue
  -> board wake and tunnel
  -> target inventory
  -> Portal rescue image write and verification
  -> explicit reboot
  -> target disk boots Portal
  -> board wake and tunnel again
  -> Portal Ping
```

Void handoff and first-boot completion are later work. They are not part of this acceptance sequence.
