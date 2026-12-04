# Settings

The [community manifest](manifest.md) supplies the value of each setting in
this table that its [grammar](manifest.md#grammar) holds. A Dropspot holds its
own values of the settings it uses, set by its operator.

`manifest.name` and `manifest.version` are part of the community's identity.
They are identifiers: every Portal schema and value comes from the manifest's
settings. HTTP/3, TLS 1.3, and RFC 7250 raw public keys identify external
standards; Cargo versions identify build artifacts. No message carries a
version marker.

| Setting | Reference value |
| --- | --- |
| `manifest.name` | URI chosen at minting |
| `manifest.version` | Semantic version, fixed at minting |
| Dropspot list: `dropspot_count` and index order | 16 Dropspots |
| `slots_per_dropspot` | 16 |
| `slot_size_bytes` | 65536 |
| `dropspots_written_per_round` | Pending |
| `dropspots_read_per_poll` | Pending |
| `journal_entries`, the most entries a catcher's journal holds | Pending |
| `opened_journal_entries`, the most entries a catcher's opened journal holds | Pending |
| `quorum`, the fraction that sets `quorum_dropspot_count`, the distinct Dropspots a window needs | Pending |
| `window_rounds`, the contiguous rounds in a window | Pending |
| `round_quorum`, the fraction that sets `round_quorum_count`, the distinct rounds a window needs | Pending |
| `round_period_ms` | Pending |
| `knock_lifetime_ms`, how long after its last round a window answers a knock | Pending |
| `dial_address_limit` | Pending |
| `request_deadline_ms` | 5000 |
| `well_known_port` | 443 |
| `write_path`, `read_path` | `/dropspot/write`, `/dropspot/read` |
| Round coordinate | `U64` per publication, starting at 0 |
| `group_secret_bytes` | 32 |
| Labels | `portal.group`, `portal.pitch.key`, `portal.window.addresses`, `portal.knock.*`, `portal.session`, `portal.session.rejoin` |
| [Components and roles](manifest.md#composition) | SHA-256, HMAC over it, ChaCha20-Poly1305, Shamir over the Ed25519 scalar field, Ed25519, and X25519, one for each role |
| `salt_bytes` | 32 |
| `data_limit_bytes`, the most bytes one `Data` carries | 16384 |
| `stream_limit`, the most streams one side of a session holds open at once | 64 |
| `stream_total`, the most streams one side opens over its session's life | 9223372036854775807 |
| `stream_window_bytes`, the most bytes a side holds unacknowledged on one stream | 1048576 |
| `session_window_bytes`, the most bytes a side holds unacknowledged across its streams | 16777216 |
| Index encoding | `U16` |
| Addresses schema and publication id width | Address list, 32-byte id |
| Tunnel keys | P-256, ECDSA-SHA256, RFC 7250 raw public keys |
| TLS | TLS 1.3, AES-128-GCM or ChaCha20-Poly1305, ALPN `h3` |
| `publication_lifetime_seconds` | 3600 |
| `handshake_budget_seconds` | 30 |
| `idle_timeout_seconds`, QUIC's `max_idle_timeout` for a tunnel | 30 |
| `rejoin_budget_seconds`, how long a started session lasts with no tunnel | 120 |
| `max_active_publications` | 64 |
