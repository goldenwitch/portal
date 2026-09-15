# Support matrix

The matrix names the technology boundary being validated, the network shape it exercises, and the gate that owns the result.

| Row | Runtime | Board transport | Address family | Trust | Validation gate | Status |
| --- | --- | --- | --- | --- | --- | --- |
| Linux desktop IPv4 fixture | Linux host (`ubuntu-24.04`) | QUIC/HTTP/3 | loopback IPv4 | pinned board certificate | fixture integration | required on pull requests |
| Linux desktop IPv6 fixture | Linux host (`ubuntu-24.04`) | QUIC/HTTP/3 | loopback IPv6 board, IPv4 tunnel | pinned board certificate | fixture integration | required on pull requests |
| Windows desktop IPv4 fixture | Windows host | QUIC/HTTP/3 | loopback IPv4 | pinned board certificate | fixture integration | required on pull requests |
| Windows desktop IPv6 fixture | Windows host (`windows-2025`) | QUIC/HTTP/3 | loopback IPv6 board, IPv4 tunnel | pinned board certificate | fixture integration | required on pull requests |
| Linux desktop host-local | Linux host (`ubuntu-24.04`) | QUIC/HTTP/3 | host-local routed IPv4 | pinned board certificate | non-loopback integration | required on pull requests |
| Windows desktop host-local | Windows host (`windows-2025`) | QUIC/HTTP/3 | host-local routed IPv4 | pinned board certificate | non-loopback integration | required on pull requests |
| Musl rescue QEMU | musl guest under QEMU/OVMF | QUIC/HTTP/3 | guest user-network IPv4 to host gateway | pinned board certificate | network boot proof | required on pull requests |
| Public production board | native Linux runner | QUIC/HTTP/3 | Cloudflare edge addresses | WebPKI | scheduled synthetic workflow, read-only | scheduled/manual |
| Public synthetic board | native Linux runner | QUIC/HTTP/3 | Cloudflare edge addresses | WebPKI | scheduled synthetic workflow, opaque post/read | scheduled/manual |
| Physical USB | target hardware | rescue entrypoint | hardware/network dependent | composition-defined | manual operator procedure | never automatic |

The public rows are intentionally outside pull-request CI because they depend on a deployed Worker and live edge networking. They never fall back to HTTP/1.1. The production row only reads; the synthetic row is the only automated public write/read test.