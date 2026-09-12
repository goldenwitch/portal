# linuximage

This repository records experiments for booting and remotely rescuing Linux systems.

## Current layout

- [Archived Void UEFI USB workflow](experiments/void-uefi-usb/README.md) contains the existing Windows, WSL, GRUB, and Void live-environment experiment.
- [Point-to-point rescue tunnel specification](spec/README.md) is the active design direction for the general solution.
- [Desktop two-process proof](portal-desktop/README.md) runs an operator and endpoint over loopback QUIC, HTTP/3, and a unary gRPC-framed exchange.

The USB workflow is kept as a runnable reference. New rescue-tunnel implementation work should follow the specification rather than extend the archived scripts by accident.