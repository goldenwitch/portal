# Testing and evidence

Tests protect customer-observable behavior. They are evidence for a named claim, not confidence theater and not a second implementation of the code under test.

## Rules

1. Name the behavior the customer needs to keep and the failure or loss path that matters.
2. State the boundary under test and the independent source of truth: a protocol vector, a separate peer, a deployed adapter, a real network path, or a recorded artifact.
3. Never validate an implementation only against another method from the same implementation when both can share the same mistake. A codec round-trip, same-binary peer, or mock response is useful fixture evidence, but it is not independent wire or production evidence.
4. Keep fixture tests narrow and label them honestly. Loopback and in-memory tests prove local mechanics; they do not prove LAN reachability, DHCP, firewall behavior, firmware, or physical boot.
5. Promote a behavior only through the boundary that matters to the customer: host-local routed networking, QEMU boot, public board transport, or physical hardware as applicable.
6. Make deterministic claims exact. Pin inputs, composition identity, protocol version, keys, seeds, and expected outputs. Use tolerances only for an identified irreducible variation and record the conditions.
7. Exercise the negative path: loss, malformed input, wrong key, stale artifact, timeout, cancellation, disconnect, and partial progress where the behavior owns those cases.
8. Keep timing, CPU, memory, and runner conditions diagnostic unless the customer contract explicitly names a budget.

## Evidence ladder

Each level answers a different question and cannot silently stand in for a higher level:

- **Invariant:** pure state, codec, parser, or reconstruction rule.
- **Adapter contract:** one boundary with a controlled peer or fixture; useful for named errors and wire shapes.
- **Process fixture:** separate processes on loopback; proves orchestration, not independent implementation correctness or routed reachability.
- **Host-local routed path:** a non-loopback address on the test host; catches socket binding and route assumptions.
- **QEMU/OVMF:** kernel, initramfs, DHCP, endpoint launch, and guest-to-host networking.
- **Public transport:** deployed board, public TLS/WebPKI, real edge networking, and the production composition shape.
- **Physical acceptance:** actual firmware, kernel console, NIC/firmware, DHCP, board publication, direct tunnel, and readback-verified artifact.

Every report should name the highest level actually exercised. A green lower-level test must not be described as physical or production proof.

## Review checklist

Before accepting a test, ask:

- What customer behavior would regress if this test failed?
- Could the implementation and expected result share one bug?
- Does the test cross the customer-relevant boundary?
- Is the fixture or peer independent enough for the claim?
- Is the failure path asserted, not merely the happy path?
- Are identity, inputs, and conditions recorded so a failure is reproducible?
- Is the result being used only at the evidence level it actually exercises?
