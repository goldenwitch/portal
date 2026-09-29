# Settings

The [community manifest](manifest.md) supplies the value of each setting in
this table that its [grammar](manifest.md#grammar) holds.

`manifest.name` and `manifest.version` are part of the community's identity.
They are identifiers: every Portal schema and value comes from the manifest's
settings. HTTP/3, TLS 1.3, and X.509 v3 identify external
standards; Cargo versions identify build artifacts. No message carries a
version marker.

| Setting | Reference value | Steps |
| --- | --- | --- |
| `manifest.name` | URI chosen at minting | 1 |
| `manifest.version` | Semantic version, fixed at minting | 1 |
| Dropspot list: `dropspot_count` and index order | 16 Dropspots | 1, 4, 5, 6, 7, 9, 12 |
| `slots_per_dropspot` | 16 | 1, 6, 7 |
| `slot_size_bytes` | 65536 | 1, 5, 6, 7, 8 |
| `dropspots_written_per_round` | Pending | 1, 4, 5, 6 |
| `dropspots_read_per_poll` | Pending | 1, 7 |
| `quorum`, the fraction that sets `quorum_dropspot_count` | Pending | 1, 4, 5, 9, 12 |
| `required_contiguous_rounds`, for discovery and readiness proof | Pending | 1, 9, 12 |
| `round_period_ms` | Pending | 1, 4, 10 |
| `round_gap_limit_ms`, gap limit and knock nonce lifetime | Pending | 1, 9, 10 |
| `mean_poll_interval_ms` | Pending | 1, 7 |
| Poll noise | Pending | 1, 7 |
| `dial_address_limit` | Pending | 1, 4 |
| `request_deadline_ms` | 5000 | 6, 7 |
| `well_known_port` | 443 | 1, 6, 7 |
| `write_path`, `read_path` | `/dropspot/{index}/write`, `/dropspot/{index}/read` | 6, 7 |
| Round coordinate | `U64` per publication, starting at 0 | 4, 5, 9, 12 |
| Discovery and tunnel labels | `portal.discovery.*`, `portal.tunnel.*`, `EXPORTER-Portal-Authorization` | 5, 8, 12 |
| Pitch cryptography | HPKE `0x0020`/`0x0001`/`0x0003`, Ed25519 | 2, 5, 8 |
| Index encoding | `U16` | 5, 8 |
| `knock_material` threshold shares, correct-opening proof, and `knock_material_share_block` schema | One index-specific share per written Dropspot at threshold `quorum_dropspot_count`; proof of opening; canonical encodings pending | 4, 5, 8, 9, 12 |
| Bootstrap schema and nonce width | Address list, name, 32-byte nonce | 4, 5, 8, 12 |
| Canonical name limits | 253-byte name, 63-byte label | 2, 4 |
| Channel id and domain limit, channel secret | 255 bytes, 32 bytes | 2, 3 |
| Certificates | X.509 v3, P-256, ECDSA-SHA256, 16-byte serial | 2, 11 |
| TLS | TLS 1.3, AES-128-GCM or ChaCha20-Poly1305, ALPN `h3` | 6, 7, 11 |
| Opening paths and headers | `/portal.Portal/Time`, `/Time/Confirm`, `portal-*` | 12 |
| Clock uncertainty | 250 ms | 12 |
| Negotiation close | `0x100`, `tunnel negotiation failed` | 12 |
| Action id limit | 255 bytes | 13 |
| `leaf_lifetime_seconds` | 3600 | 11 |
| `max_peer_leaf_span_seconds` | 86400 | 11 |
| `publication_lifetime_seconds` | 3600 | 4, 14 |
| `handshake_budget_seconds` | 30 | 11, 12 |
| `max_connection_seconds` | 3600 | 11, 12 |
| `clock_skew_seconds` | 30 | 11 |
| `max_concurrent_handshakes` | 64 | 11 |
| `max_active_publications` | 64 | 4 |
| `max_pending_verifications` | 256 | 11 |
