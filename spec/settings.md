# Settings

The [community manifest](manifest.md) supplies the value of each setting in
this table that its [grammar](manifest.md#grammar) holds. A Dropspot holds its
own values of the settings it uses, set by its operator.

`manifest.name` and `manifest.version` are part of the community's identity.
They are identifiers: every Portal schema and value comes from the manifest's
settings. HTTP/3, TLS 1.3, and RFC 7250 raw public keys identify external
standards; Cargo versions identify build artifacts. No message carries a
version marker.

| Setting | Reference value | Steps |
| --- | --- | --- |
| `manifest.name` | URI chosen at minting | 1 |
| `manifest.version` | Semantic version, fixed at minting | 1 |
| Dropspot list: `dropspot_count` and index order | 16 Dropspots | 1, 4, 5, 6, 7, 9 |
| `slots_per_dropspot` | 16 | 1, 6, 7 |
| `slot_size_bytes` | 65536 | 1, 4, 5, 6, 7, 8 |
| `dropspots_written_per_round` | Pending | 1, 4 |
| `dropspots_read_per_poll` | Pending | 1, 7 |
| `journal_entries`, the most entries a catcher's journal holds | Pending | 1, 7 |
| `opened_journal_entries`, the most entries a catcher's opened journal holds | Pending | 1, 8 |
| `quorum`, the fraction that sets `quorum_dropspot_count`, the distinct Dropspots a window needs | Pending | 1, 4, 5, 9 |
| `window_rounds`, the contiguous rounds in a window | Pending | 1, 4, 5, 9, 10 |
| `round_quorum`, the fraction that sets `round_quorum_count`, the distinct rounds a window needs | Pending | 1, 4, 9 |
| `round_period_ms` | Pending | 1, 4, 10 |
| `knock_lifetime_ms`, how long after its last round a window answers a knock | Pending | 1, 10 |
| `dial_address_limit` | Pending | 1, 4 |
| `request_deadline_ms` | 5000 | 7 |
| `well_known_port` | 443 | 1, 6, 7 |
| `write_path`, `read_path` | `/dropspot/write`, `/dropspot/read` | 6, 7 |
| Round coordinate | `U64` per publication, starting at 0 | 4, 5, 9 |
| `group_secret_bytes` | 32 | 2 |
| Labels | `portal.group`, `portal.pitch.key`, `portal.window.addresses`, `portal.knock.*`, `portal.session`, `portal.session.rejoin` | 2, 4, 5, 8, 9, 10, 12 |
| [Components and roles](manifest.md#composition) | SHA-256, HMAC over it, ChaCha20-Poly1305, Shamir over the Ed25519 scalar field, Ed25519, and X25519, one for each role | 1, 2, 4, 5, 8, 9, 10, 11, 12 |
| `salt_bytes` | 32 | 5, 8 |
| `data_limit_bytes`, the most bytes one `Data` carries | 16384 | 12 |
| Index encoding | `U16` | 5, 8 |
| Addresses schema and publication id width | Address list, 32-byte id | 4, 5, 8, 9, 10 |
| Tunnel keys | P-256, ECDSA-SHA256, RFC 7250 raw public keys | 10, 11 |
| TLS | TLS 1.3, AES-128-GCM or ChaCha20-Poly1305, ALPN `h3` | 6, 7, 11 |
| `publication_lifetime_seconds` | 3600 | 4 |
| `handshake_budget_seconds` | 30 | 11, 12 |
| `idle_timeout_seconds`, QUIC's `max_idle_timeout` for a tunnel | 30 | 11 |
| `rejoin_budget_seconds`, how long a session lasts with no tunnel | 120 | 12 |
| `max_active_publications` | 64 | 4, 10 |
