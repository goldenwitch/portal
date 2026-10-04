# Step 12: Authorize and agree time

On the TLS connection, both sides prove they are members of the group and
agree a shared clock offset for the tunnel's life.

## Who

The catcher and the pitcher.

## Settings

| Setting | Used for |
| --- | --- |
| `required_contiguous_rounds` | Number of round records in `run_block` |
| Tunnel labels and exporter label | `tunnel_key`, `tunnel_context`, `exporter_value`, proofs |
| Opening paths and `portal-*` headers | The two opening requests |
| Clock uncertainty (250 ms) | Time agreement |
| Negotiation close (code `0x100`, reason `tunnel negotiation failed`) | Failure signalling |
| `handshake_budget_seconds`, `max_connection_seconds` | Pending and ready deadlines |

## Requirements

**Connection-bound proofs**

Both peers finish mutual TLS. The catcher also proves the `run_block`
described below before the pitcher sends the stage-2 response. From the
connection, the knock's `round_key` ([step 10](10-knock.md)), and the
`bootstrap` (the pitcher's registered publication supplies it; catcher input
only selects the entry):

```math
\begin{aligned}
\mathtt{tunnel\_key} &=
  \operatorname{HMAC\text{-}SHA256}(\mathtt{round\_key},
    \operatorname{Text}(\mathtt{"portal.tunnel.key"})) \\
\mathtt{tunnel\_context} &=
  \operatorname{Text}(\mathtt{"portal.tunnel.context"}) \Vert
  \mathtt{community\_hash} \Vert \mathtt{bootstrap\_digest} \Vert
  \mathtt{publication\_nonce} \Vert
  \operatorname{Text}(\mathtt{"catcher"}) \Vert
  \operatorname{Text}(\mathtt{"pitcher"}) \\
\mathtt{exporter\_value} &=
  \operatorname{TLS\text{-}Exporter}(\mathtt{"EXPORTER-Portal-Authorization"},
    \operatorname{SHA256}(\mathtt{tunnel\_context}), 32) \\
\operatorname{Proof}(\mathtt{stage},\mathtt{fields}) &=
  \operatorname{HMAC\text{-}SHA256}(\mathtt{tunnel\_key},
    \operatorname{Text}(\mathtt{"portal.tunnel.proof"}) \Vert
    \mathtt{exporter\_value} \Vert
    \operatorname{SHA256}(\mathtt{tunnel\_context}) \Vert
    \operatorname{U8}(\mathtt{stage}) \Vert
    \operatorname{Prefixed}(\mathtt{fields}))
\end{aligned}
```

Only the pitcher and a member that opened a quorum of the final round's
pitches hold `round_key`.
`TLS-Exporter` is the TLS 1.3 exporter of RFC 8446 section 7.5; with quinn the
label and context go directly to `Connection::export_keying_material`, and
exporter failure aborts authorization. `community_hash` is the raw 32-byte
[community hash](../manifest.md#community-hash), and role order is always
catcher then pitcher. Both peers use `bootstrap`,
never a socket address observed after NAT or QUIC migration. Portals of
different groups or communities therefore derive different proofs. The
exporter value stays out of headers and diagnostics.

| Stage | Sender and meaning | `fields` |
| --- | --- | --- |
| 1 | Catcher time request and `run_block` | $\operatorname{I64}(\mathtt{catcher\_sent\_ms}) \Vert \operatorname{SHA256}(\mathtt{run\_block})$ |
| 2 | Pitcher time response | $\operatorname{I64}(\mathtt{catcher\_sent\_ms}) \Vert \operatorname{I64}(\mathtt{pitcher\_received\_ms}) \Vert \operatorname{I64}(\mathtt{pitcher\_sent\_ms}) \Vert \operatorname{I64}(\mathtt{lifetime\_ms})$ |
| 3 | Catcher confirmation | The four timestamps (catcher-sent, pitcher-received, pitcher-sent, catcher-received) as `I64`, then `I64(chosen_lifetime_ms)` |
| 4 | Pitcher acknowledgement | The same four timestamps and chosen lifetime |
| 5 | Catcher action ([step 13](13-carry-actions.md)) | $\operatorname{Text}(\mathtt{action\_id}) \Vert \operatorname{U64}(\mathtt{sequence}) \Vert \operatorname{I64}(\mathtt{not\_before\_ms}) \Vert \operatorname{I64}(\mathtt{expires\_ms})$ |

A proof cannot move to another connection or the opposite direction.

**Run block**

- The catcher MUST send exactly `required_contiguous_rounds` records of one
  publication, in round-number order, ending at the round whose knock nonce
  the pitcher accepted. Each record after the first MUST have a round number
  exactly one greater than its predecessor
  ([encoding](../encoding.md#run-block)).
- The pitcher MUST compare each record's `knock_material` in constant time
  with the one it kept for that round ([step 4](04-publish.md)), and MUST
  reject a block that is missing, malformed, not contiguous, or holds any
  record that differs. Only a catcher that opened a quorum of a round's
  pitches knows that round's `knock_material`.
- The stage-1 connection-bound proof MUST cover `SHA256(run_block)`. The
  catcher sends the block in the stage-1 body. The pitcher MUST verify the
  block before returning the stage-2 time response; without a valid block, the
  session MUST NOT become ready.
- The block proves the catcher consumed every round of the run, not that a
  particular physical Dropspot delivered them; Dropspots provide no trusted
  read receipts.

**Opening exchange**

1. The catcher sends `POST /portal.Portal/Time`, carrying
   `portal-publication-nonce`,
   `portal-bootstrap-digest` (`bootstrap_digest`), `portal-session-proof`
   (stage 1), and `portal-time-catcher-sent-ms`; its body is
   `run_block`.
2. The pitcher selects the active publication by nonce, checks the digest,
   method, and path, and verifies
   the stage-1 proof and `run_block`. Only then does it return `200 OK`
   with `portal-time-pitcher-received-ms`,
   `portal-time-pitcher-sent-ms`, `portal-time-lifetime-ms` (its remaining
   connection lifetime), and the stage-2 proof.
3. The catcher verifies stage 2, samples its receive time, chooses the minimum
   of its own remaining connection lifetime and the pitcher's offer, and sends
   `POST /portal.Portal/Time/Confirm` with the four timestamps, the chosen
   lifetime, and the stage-3 proof.
4. The pitcher checks that the publication is still active, that the three
   timestamps it already knows match exactly, that
   `0 < chosen_lifetime_ms <= offered_lifetime_ms`, and the stage-3 proof, then
   returns `200 OK` with the chosen lifetime and the stage-4 proof.
5. The catcher verifies stage 4 and the echoed lifetime, rechecks its
   credentials and deadline, and only then returns from `connect`.

Each recognized header occurs exactly once; decimal integers use the shortest
base-10 form; the stage-1 body is the canonical `run_block`, and all other
bodies are empty. Query strings, unexpected requests, and out-of-order requests
fail the exchange. The pitcher processes the requests in order,
rejects any speculative stream while the confirmation gate is closed, and
exposes no application request before the exchange completes. A connection
binds one bootstrap. Any failure closes the connection with the
negotiation close code and reason and returns a typed local error.

**Readiness**

The pitcher sends the stage-4 acknowledgement, then atomically checks that its
`MintedPortal` is active, the publication and its expiry, and the connection
deadlines before promoting the connection to ready. Publication retirement and
this commit are serialized: retirement first rejects the negotiation, readiness
first leaves the connection under its own deadline. The catcher applies its own
`MintedPortal` and deadline checks when it commits readiness.

**Time agreement**

Both peers compute a `WakeTimeAgreement` from the four timestamps, the clock
uncertainty, and the chosen lifetime.

- The agreement is negotiated once as a symmetric offset and stays valid for
   the tunnel's life. `valid_until_shared_millis` is its shared-time expiry,
   established at the agreed shared time plus the chosen connection lifetime;
   there is no separate agreement lifetime.
- It stores the catcher and pitcher offsets, the uncertainty, and the shared
  establishment and expiry times. For either role, the window derived from a
  local sample contains the true shared instant.
- Every remainder discarded by integer halving (odd offset numerator, odd
  offset, odd catcher midpoint, odd network delay) adds one millisecond to the
  reported uncertainty.
- Negotiation rejects a non-32-byte publication nonce, a non-positive or over-offer
  lifetime, reversed timestamp pairs, a negative network delay, and arithmetic
  overflow.

## Hands on

A ready tunnel and its `WakeTimeAgreement`, to [step 13](13-carry-actions.md).
The session exposes them through `agreement` and `publication_nonce`.
