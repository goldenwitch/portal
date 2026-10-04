# Proposal: Dual key regression for group keys

Status: not adopted. This was drafted as the text of
[step 2](../spec/steps/02-mint-portal.md) and replaced by a static group
secret before it was committed. It is kept for review and could be adopted
later if its benefits justify its cost. Nothing here is normative.

## Context

Portal lets the members of a group find each other through Dropspots and then
open a direct tunnel. A Dropspot is public storage of fixed-size slots with
two operations: anyone can write one slot-sized value to a slot the Dropspot
picks uniformly at random, and anyone can read every slot. Writers and readers
are anonymous. A pitcher, the member that wants to be found, only writes
sealed pitches. A catcher, the member looking for it, only reads, and tries to
open every slot it reads.

Today a group has a human-readable, non-unique `group_label` and one
`group_secret`, drawn once by a single minter and copied to every member. The
label is included in key derivation; the secret length is
`group_secret_bytes` in the community manifest. Pitches are sealed under it
([step 5](../spec/steps/05-seal-pitches.md)):

```text
group_key   = HMAC-SHA256(group_secret,
                Text("portal.group") || community_hash || Text(group_label))
sealing_key = HMAC-SHA256(group_key, Text("portal.pitch.key") || U16(index) || salt)
round_data  = U64(round) || I64(witnessed_ms) || Prefixed(bootstrap)
    || knock_material_share
pitch       = salt || ChaCha20-Poly1305(sealing_key, nonce = 12 zero bytes,
                  aad = empty, Prefixed(round_data) || zero padding)
```

`||` concatenates, `U16` and `U64` are big-endian unsigned integers, `I64` is
big-endian two's complement, and `Text(x)` and `Prefixed(x)` are
`U32(|x|) || x` ([encoding](../spec/encoding.md)). `index` is the Dropspot's
position in the community's list and never appears in the pitch, so a pitch
copied to another Dropspot fails to open. `salt` is 32 fresh bytes per pitch.
`bootstrap` holds the pitcher's literal IP addresses and a publication nonce.
`knock_material` is a fresh scalar per round, Shamir-shared across the round's
Dropspots. Knock and tunnel keys derive from it, and the tunnel itself is
TLS 1.3 with fresh ephemeral credentials.

The group key therefore protects discovery only. Every pitch ever written is
visible to Dropspot operators and to every reader, and can be recorded
indefinitely at no cost. Whoever later obtains any copy of a static
`group_secret` can open every recorded pitch and learn:

- which slots held the group's pitches;
- every pitcher's IP addresses and witnessed times over the group's life;
- each round's `knock_material`. Combined with recorded network traffic, this
  confirms which packets were knocks for which round, and so which catcher
  addresses reached which pitchers.

It learns no tunnel content, because TLS 1.3 key exchange is ephemeral and a
round key does not recover TLS traffic keys. Each knock nonce expires after
`round_gap_limit_ms` and is accepted at most once, so old rounds cannot
start new tunnels. This proposal aims to limit that retroactive exposure of
discovery metadata.

## Construction

A group is minted for an interval of epochs `first..last`, with
`first <= last`. The minter draws a 32-byte `seed` from secure entropy,
derives the two chain ends, and erases `seed`:

```text
forward(first) = HMAC-SHA256(seed, Text("portal.group.forward"))
backward(last) = HMAC-SHA256(seed, Text("portal.group.backward"))
```

Every member receives `first`, `last`, `forward(first)`, and `backward(last)`,
and derives epoch keys by dual key regression:

```text
epoch(t)        = floor(t / epoch_seconds)        for Unix time t in seconds
forward(e + 1)  = SHA256(Text("portal.group.forward.step") || forward(e))
backward(e - 1) = SHA256(Text("portal.group.backward.step") || backward(e))
epoch_key(e)    = HMAC-SHA256(forward(e) || backward(e),
                 Text("portal.group.epoch") || community_hash
                    || Text(group_label) || U64(e))
```

`epoch_key(e)` replaces `group_key` in `sealing_key`. Nothing else in sealing
changes. The HMAC key `forward(e) || backward(e)` is 64 bytes, exactly one
SHA-256 block, so HMAC uses it without hashing it first.

- An epoch key exists only for `first <= e <= last`, and only while the
  member still holds `forward(e)`.
- A pitcher seals under its current epoch. A catcher opens under its current
  epoch and, within `clock_skew_seconds` of an epoch boundary, under the
  adjacent epoch too.
- A member leaves epoch `e` once its clock passes the end of `e` plus
  `clock_skew_seconds`. It then erases `forward(e)` and keeps
  `forward(e + 1)`.
- The chain values serve only to derive epoch keys.
- The stored credential is

  ```text
  minted_portal = Prefixed(manifest) || community_hash || Text(group_label)
     || U64(first) || U64(last) || U64(current) || forward(current)
     || backward(last)
  ```

  where `current` is the earliest epoch whose forward value the member still
  holds, and `first <= current <= last`. A member rewrites it each time it
  leaves an epoch.

The community manifest would gain an `epoch_seconds` setting that must exceed
`2 x clock_skew_seconds`. The labels `portal.group.forward`,
`portal.group.backward`, `portal.group.forward.step`,
`portal.group.backward.step`, and `portal.group.epoch` would replace
`portal.group`.

## Claimed properties

1. **Forward secrecy for discovery.** A member compromised during epoch `e`
   reveals no `epoch_key(e')` for `e' < e`, because the forward chain cannot
   be run backward.
2. **Bounded lifetime.** No one, including a compromised member, can derive
   `epoch_key(e)` for `e > last`, because the backward chain cannot be run
   forward.
3. **A clock selects but never gates.** A wrong clock yields no key the
   member could not already derive. It can cost availability, never
   confidentiality or authenticity.
4. **Bounded replay age.** A recorded pitch opens only within its epoch and
   the skew window around it.

## Assessment

These points are why step 2 adopted the static secret instead. They are
offered for review, not as settled.

### The backward chain buys nothing in this group model

Dual key regression comes from settings where a key holder grants someone else
access to a sub-interval (Droplet). A Portal group has one interval, every
member holds all of it, and the seed is erased. Without the backward chain, a
thief holding `forward(e)` could derive keys past `last`. But every honest
member stops at `last` by a local check, so after `last` there is nothing
left to read and no one left to deceive.

The backward chain also enables something Portal does not want. Any member can
derive `forward(a)` and `backward(b)` for `current <= a <= b <= last` and hand
out a valid credential for the narrower interval `a..b`. Members could then
mint sub-members offline, which breaks the rule that the only other kind of
member is a copy of an existing one.

### Forward secrecy is bounded by the oldest surviving copy

Every member receives `forward(first)`. Distribution channels, backups, images
of powered-off devices, and members that stop advancing all hold early forward
values. An adversary who records Dropspots needs only one of these to open
everything from that epoch on. No member can verify that the others have
advanced, because members are indistinguishable and share no channel other
than the Dropspots. Restoring a backup silently undoes erasure.

### Discovery starts to depend on clocks

Without epochs, discovery needs no clock agreement: contiguity compares only
witnessed times from the pitcher's own clock
([step 9](../spec/steps/09-observe-and-hand-off.md)). Under this proposal, if
a pitcher's and a catcher's clocks differ by `D`, discovery fails for roughly
`|D| - clock_skew_seconds` of every epoch, and fails entirely once `|D|`
approaches `epoch_seconds`. The failure is silent: pitches simply do not open.

To be fair to the proposal, tunnels already depend on clocks. In
[step 11](../spec/steps/11-handshake.md), a leaf is issued with
`notBefore = issuer_now - clock_skew_seconds` and accepted only when
`notBefore <= now + clock_skew_seconds`. Peers whose clocks differ by more
than `2 x clock_skew_seconds` therefore already fail the handshake. The added
cost is that discovery, which today tolerates any clock, would start failing
at smaller disagreements than tunnels, and without an explicit error.

### The credential becomes mutable

The stored form changes every epoch. The draft never specified how to rewrite
it safely across a crash, and copies of one group drift apart. The rule "the
file is the credential" becomes "the newest file is the credential".

### Hardware confinement is unclear

The draft allowed members to keep chain values in non-exportable hardware
storage. That needs a key store that evaluates `SHA256(label || stored)` and
keeps the result as a new non-exportable key. We know of no mainstream key
store that does this. TPM 2.0 derived objects (`TPM2_CreateLoaded` with a
derivation parent) are the closest candidate and were not evaluated. A static
`group_key`, by contrast, is an ordinary HMAC-SHA256 key, which Android
Keystore and TPM 2.0 can hold.

### Replay age is already bounded

Knock nonces expire `round_gap_limit_ms` after their round by the pitcher's
clock, and each is accepted at most once, so a replayed run already cannot
start a tunnel. The epoch bound adds only one thing. It limits how long a
replayed run can lead catchers to knock at an address the pitcher has left,
which reveals each catcher's address and one opaque packet to whoever holds
that address now.

### Weight

The proposal adds:

- a manifest setting and its constraint;
- five labels in place of one;
- epoch selection, and trial opening under up to two keys near boundaries;
- a mutable stored form and its erasure rules.

All of this protects discovery metadata only.

## Alternatives

- **Static secret (adopted).** One `group_secret` and no epochs. Re-minting
  the group and replacing every member's credential gives coarse forward
  secrecy at whatever cadence a deployment chooses.
- **Forward chain only.** Drop `backward` and enforce `last` as a local check.
  This keeps property 1, removes sub-interval delegation, and halves the
  chain state. Always accepting epochs `e - 1`, `e`, and `e + 1` would widen
  clock tolerance to about one epoch. The cost is up to three trial openings
  per slot, and erasure that lags one epoch behind.
- **Group key agreement or ratcheting, for example MLS (RFC 9420).** This
  gives real forward secrecy and post-compromise security, but needs member
  identities and messages between members. Portal members are deliberately
  indistinguishable. Their only shared medium is the Dropspots, which pitchers
  never read and catchers never write.

## Questions for reviewers

1. Is the instantiation sound: SHA-256 with distinct labels for the chain
   steps, and HMAC-SHA256 keyed by the 64-byte `forward(e) || backward(e)` for
   epoch keys? Would HMAC chain steps, or HKDF for `epoch_key`, be preferable?
2. In a single-interval group with an erased seed, does the backward chain
   provide any property not listed here?
3. Is forward secrecy worth having when the oldest surviving copy bounds it?
   Is there a construction that lets members detect stale copies without
   identities or a channel between members?
4. Can epochs be selected without wall clocks, given that pitchers never read
   Dropspots and catchers never write them?
5. Is there a key store that can hold and evolve `forward(e)` without
   exporting it?

## References

| Part | Source |
| --- | --- |
| Backward chain, and epoch keys derived from chain values rather than taken from them | Key regression: Fu, Kamara, Kohno, "Key Regression: Enabling Efficient Key Distribution for Secure Distributed Storage", NDSS 2006; full version [IACR ePrint 2005/303](https://eprint.iacr.org/2005/303) |
| Forward chain with erasure | Forward-secure key evolution: Bellare, Yee, "Forward-Security in Private-Key Cryptography", CT-RSA 2003; full version [IACR ePrint 2001/035](https://eprint.iacr.org/2001/035) |
| Both chains bounding an interval of epochs | Dual-key regression: Shafagh, Burkhalter, Hithnawi, Ratnasamy, "Droplet: Decentralized Authorization and Access Control for Encrypted Data Streams", USENIX Security 2020, section 3.1; [arXiv 1806.02057](https://arxiv.org/abs/1806.02057) |
