# Formal protocol models

These TLA+ modules formalize the shared Portal protocol boundaries that are
implemented in `portal` and consumed by `portal-desktop`. They are abstract
models of the protocol layer; Rust remains the executable implementation and
boot-image mechanics remain deployment contracts.

| Module | Rust correspondence | Primary safety claim |
| --- | --- | --- |
| `PortalLifecycle.tla` | `BoardMovement`, `WakeNegotiation`, `TunnelHandshake`, `ProtocolSession` | phases advance by consuming the previous valid phase |
| `PortalChannel.tla` | `PortalChannelCodec`, `ContinuousDecryption` | packet identity is bound to channel/endpoint and authenticated rounds are contiguous |
| `BoardQuorum.tla` | `BoardEndpointService`, `select_highest_quorum_candidate`, publication confirmations | quorum counts distinct endpoints and accepts the freshest matching candidate |
| `TimeAgreement.tla` | `WakeTimeAgreement`, `ActionValidity` | an action is accepted under the same session basis and shared time window |

Each module has a finite TLC configuration. The configurations deliberately
use small sets; they check invariants over representative state spaces rather
than claim a production-sized exhaustive run.

Run the models with the Rust-native `tla-rs` checker. Pass `--allow-deadlock`:
the models contain valid terminal states such as a completed protocol session
and a resolved quorum.

```powershell
$tla = "$env:TEMP\tla-rs-portal\bin\tla.exe"
& $tla PortalLifecycle.tla --config PortalLifecycle.cfg --allow-deadlock
& $tla PortalChannel.tla --config PortalChannel.cfg --allow-deadlock
& $tla BoardQuorum.tla --config BoardQuorum.cfg --allow-deadlock
& $tla TimeAgreement.tla --config TimeAgreement.cfg --allow-deadlock
```

The Rust correspondence remains authoritative for executable behavior. Current
unit and process tests include `protocol_phases_consume_the_previous_phase`,
`portal_channel_generation_separates_boots_and_rounds`,
`continuous_decryption_ignores_duplicate_and_skipped_rounds`,
`action_validity_requires_the_agreed_basis_and_full_uncertainty_window`, and
the board quorum tests in `portal-desktop`.
