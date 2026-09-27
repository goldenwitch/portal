# Dropspot binding proposal

2026-09-22

## Scope and status

This proposal specifies how a pitch is tied to the one dropspot it is written to, so that a copy written to any other dropspot is useless. The quorum rule and capture floors of the [Dropspot core specification](Dropspot%20core%20specification.md) depend on it.

Binding asks nothing new of a dropspot. It is carried entirely by how the pitcher seals a pitch and how the catcher opens one. Dropspot indexes come from the community's parameters, fixed by its minted manifest.

The pitch construction itself is defined in the Portal specifications. This proposal fixes what that construction must achieve and where the index enters it.

The words MUST, MUST NOT, SHOULD and MAY are used as in RFC 2119.

## The problem

- A write needs no identity, and a read returns every slot. Anyone who reads dropspot A can write the bytes they found to dropspot B.
- Without binding, a catcher would open that copy at B and count B toward the round's quorum. One reader of one dropspot could bring a round to quorum across the whole community, with no dropspot colluding.
- A dropspot cannot prevent this. A copy is an ordinary write, and nothing distinguishes it from the pitcher's own.

Only a holder of the preshared trust can tie a pitch to a dropspot, so binding belongs to the pitcher and the catcher.

## The dropspot index

- The community's parameters list its dropspots in order. A dropspot's index is its position in that list.
- A write is addressed to exactly one index. A write request SHOULD carry the index it is addressed to, so that a host serving several dropspots can route it and a dropspot can refuse a write meant for another.
- An index has meaning only within one community. The list and community identity are fixed when the community is minted.

## Sealing

- The pitcher MUST seal each pitch with the index it writes that pitch to as part of its cryptographic context.
- The base discovery context `D` is defined in [step 5](../spec/steps/05-seal-pitches.md). It includes the community hash, channel grant, and portal identities and discovery keys. The pitcher forms `X = D || U16(i)`.
- `X` MUST feed both HPKE's `info` and the pitcher's signature input, as defined in step 5.
- The community hash and index MUST NOT appear in the pitch bytes; they affect its cryptographic context only.
- Opening MUST fail whenever the index used to open differs from the index used to seal.
- The pitcher seals one pitch per dropspot per round. A round therefore produces N different pitches.

## Opening

- The catcher MUST open each slot using the index of the dropspot it addressed the read to. It MUST NOT take the index from the read response.
- A slot that fails to open is ignored. A copied pitch cannot be told apart from any other slot that fails.
- A pitch opened from a read of index i counts only toward dropspot i. A round observed at quorum therefore has pitches opened under at least ceil(q x N) distinct indexes.

## Cost

- The pitcher performs N seals per round. A pitcher already needs this, because identical bytes on every dropspot would let colluding dropspots link one round's pitches.
- The catcher performs one open attempt per slot, as it would without binding. It never tries more than one index per slot.
- Binding adds no bytes to a pitch and no operation to a dropspot.

## Security properties

**Claimed**

- A pitch copied to another dropspot fails to open there, so it cannot help any round reach quorum.
- Presenting a recorded round at quorum takes ceil(q x N) distinct Dropspot indices, each holding a pitch sealed to its own index. This is what lets relation 3 of the core specification count colluding indices.
- The bytes of one round's pitches do not link them across dropspots.

**Not claimed**

- Preventing a dropspot from re-presenting its own earlier pitches. The core specification's run rules and the [Portal knock proposal](Portal%20knock%20proposal.md) cover that.
- Detecting a host that routes writes or reads for one index to another. Pitches then fail to open, which costs availability but never counts a pitch at the wrong dropspot.
- Hiding the index from a dropspot or the network path. Indexes are public community parameters.

Community-hash binding is defined in [step 5](../spec/steps/05-seal-pitches.md); it is separate from this proposal's Dropspot-index binding.

