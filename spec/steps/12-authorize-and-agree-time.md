# Step 12: Authorize and agree time

On the authenticated connection, both sides prove they hold the channel secret
for this rendezvous and agree a shared clock offset for the tunnel's life.

## Who

The catcher and the pitcher.

## Settings

| Setting | Scope | Used for |
| --- | --- | --- |
| q and N | Community | Threshold for each round's `KM` shares |
| P, contiguous rounds | Community | Number of round records in `km_share_block` |
| Tunnel labels and exporter label | Protocol | `C`, exporter, proofs |
| Opening paths and `portal-*` headers | Protocol | The two opening requests |
| Clock uncertainty (250 ms) | Protocol | Time agreement |
| Negotiation close (code `0x100`, reason `tunnel negotiation failed`) | Protocol | Failure signalling |
| `handshake_budget_seconds`, `max_connection_seconds` | Local | Pending and ready deadlines |

## Requirements

**Connection-bound proofs**

Both peers finish mutual TLS and check the selected peer identity and grant.
The catcher also proves the contiguous `KM` share block described below before
the pitcher sends the stage-2 response. From the connection and the bootstrap
`B` (the pitcher's registered publication supplies it; catcher input only
selects the entry):

```text
C = Text("portal.tunnel.context") || community_hash || BH
   || Text(server_name) || publication_nonce
    || Text(channel_domain) || Text(channel_id)
    || catcher_identity_digest || pitcher_identity_digest
    || Text("catcher") || Text("pitcher")
X_tls = TLS-Exporter("EXPORTER-Portal-Authorization", SHA256(C), 32)
Proof(stage, fields) = HMAC-SHA256(channel_key,
   Text("portal.tunnel.proof") || X_tls || SHA256(C)
    || U8(stage) || V(fields))
```

`TLS-Exporter` is the TLS 1.3 exporter of RFC 8446 section 7.5; with quinn the
label and context go directly to `Connection::export_keying_material`, and
exporter failure aborts authorization. Digests come from the verified identity
path, `community_hash` is the raw 32-byte identity verified from the same
manifest, and role order is always catcher then pitcher. Both peers use `B`,
never a socket address observed after NAT or QUIC migration. Profiles from
different community hashes therefore derive different tunnel contexts. The
exporter value stays out of headers and diagnostics.

| Stage | Sender and meaning | `fields` |
| --- | --- | --- |
| 1 | Catcher time request and `km_share_block` | `I64(catcher_sent_ms) || SHA256(km_share_block)` |
| 2 | Pitcher time response | `I64(catcher_sent_ms) || I64(pitcher_received_ms) || I64(pitcher_sent_ms) || I64(lifetime_ms)` |
| 3 | Catcher confirmation | The four timestamps (catcher-sent, pitcher-received, pitcher-sent, catcher-received) as `I64`, then `I64(chosen_lifetime_ms)` |
| 4 | Pitcher acknowledgement | The same four timestamps and chosen lifetime |
| 5 | Catcher action ([step 13](13-carry-actions.md)) | `Text(action_id) || U64(sequence) || I64(not_before_ms) || I64(expires_ms)` |

A proof cannot move to another connection or the opposite direction.

**Contiguous `KM` share block**

- The catcher MUST send exactly P round records, in round-number order. They
   MUST belong to one publication, end at the round whose `KM` nonce was used
   for the knock, and satisfy step 9's witnessed-time contiguity rule. Each
   record after the first MUST have a round number exactly one greater than its
   predecessor; the block MUST contain no skipped or duplicate rounds.
- Within each record, every opened pitch MUST agree on the publication, round
   number, witnessed time, and `B`. The final record's reconstructed `KM` nonce
   MUST equal the nonce accepted in the knock, and its `B` MUST equal the
   pitcher's registered bootstrap.
- Each record MUST contain exactly `ceil(q x N)` distinct index-bound pitches.
  For each pitch, it MUST include the exact S-byte sealed pitch, the opened
  contents (including its `KM` share and pitch signature), and a cryptographic
  proof that the provisioned catcher private decryption key correctly opens
  that pitch to those contents. The catcher MAY use a different quorum of
  indexes for each round. Shares MUST reconstruct that round's `KM` under the
  scheme in [step 5](05-seal-pitches.md); shares from different rounds MUST NOT
  be combined.
- Each opening proof MUST bind the exact sealed pitch bytes, Dropspot index,
  and expected catcher public key for this grant. The proof MUST NOT reveal the
  catcher's private decryption key. The pitcher MUST verify each opening proof,
   pitch signature, and index binding; reconstruct every round's `KM`; and
   verify the publication, round, witnessed time, and bootstrap against the
   signed contents. Signatures or plaintext shares alone are insufficient
   because the pitcher created them and already knows the shares. A block that
   is missing, malformed, not contiguous, fails an opening proof, or has fewer
   than a quorum of distinct indexes for any round MUST be rejected.
- The stage-1 connection-bound proof MUST cover `SHA256(km_share_block)`. The
   catcher sends the block in the stage-1 body. The pitcher MUST verify the
   block before returning the stage-2 time response; without a valid block, the
   session MUST NOT become ready.
- The block proves correct opening of the included sealed pitches, not that a
   particular physical Dropspot delivered them; Dropspots provide no trusted
   read receipts.

**Opening exchange**

1. The catcher sends `POST /portal.Portal/Time` with authority
   `server_name`, carrying `portal-publication-nonce`,
   `portal-bootstrap-digest` (`BH`), `portal-session-proof` (stage 1), and
   `portal-time-catcher-sent-ms`; its body is `km_share_block`.
2. The pitcher selects the active publication by nonce and authenticated
   catcher grant, checks the digest, authority, method, and path, and verifies
   the stage-1 proof and `km_share_block`. Only then does it return `200 OK`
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
base-10 form; the stage-1 body is the canonical `km_share_block`, and all other
bodies are empty. Query strings, unexpected requests, and out-of-order requests
fail the exchange. The pitcher processes the requests in order,
rejects any speculative stream while the confirmation gate is closed, and
exposes no application request before the exchange completes. A connection
binds one bootstrap and one grant. Any failure closes the connection with the
negotiation close code and reason and returns a typed local error.

**Readiness**

The pitcher sends the stage-4 acknowledgement, then atomically checks the
active profile snapshot, the publication and its expiry, and the connection
deadlines before promoting the connection to ready. Publication retirement and
this commit are serialized: retirement first rejects the negotiation, readiness
first leaves the connection under its own deadline. The catcher applies its own
snapshot and deadline checks when it commits readiness.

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

## Source

Not covered by the proposals.

## Pending

- The threshold-sharing scheme, cryptographic correct-opening proof, and
   canonical encodings of `KM` shares and `km_share_block`.
