# Runtime monitoring of untrusted endpoints and failure handling in session types

Method note: WebSearch worked, but WebFetch failed (DNS refused by the session network policy) for every primary-source host tried: arxiv.org, demangeon.perso.lip6.fr, mrg.cs.ox.ac.uk, jgbm.github.io, homepages.inf.ed.ac.uk, www.cs.cmu.edu, www.andrew.cmu.edu, lmcs.episciences.org. So the cited findings below come from search-result abstracts, metadata and snippets, not from full texts. Points marked "[prior knowledge, unverified here]" come from the researcher's background knowledge of these papers and could not be checked against the text in this session. The report writer should treat them as plausible but unconfirmed.

## Q1. Dynamic/runtime monitoring: what local monitoring preserves against unchecked or hostile endpoints, and what it cannot detect

### Takeaway
Local monitors derived from multiparty session types (MPST) can enforce safety. Every message a monitored endpoint sends or accepts matches its local type. This holds without trusting the endpoint, and monitoring is transparent to well-behaved endpoints. Under an untrusted-process threat model, Gommerstadt/Jia/Pfenning add blame: when an alarm fires, the culprit is one of a small, specified set of processes. Local monitors check only observable, prefix-closed (safety) behaviour. Liveness (the peer eventually replies) and the semantic truth of payloads are outside what a local monitor can decide.

### Cited Findings
- Bocchi, Chen, Demangeon, Honda, Yoshida, "Monitoring networks through multiparty session types", FORTE 2013 (LNCS) and Theoretical Computer Science 669:33–58, 2017. It builds a theory of a monitored π-calculus for safety assurance of asynchronously communicating distributed components. It proves local/global safety, transparency and session fidelity for monitored networks, using bisimilarity and barbed congruence. Running example: an ATM protocol. — [Kent KAR record](https://kar.kent.ac.uk/60279); [Springer FORTE 2013](https://link.springer.com/doi/10.1007/978-3-642-38592-6_5); [Imperial Spiral](https://spiral.imperial.ac.uk/entities/publication/77630c16-97cf-4768-89be-3c6b7d2b18c6)
- Predecessor: Chen, Bocchi, Deniélou, Honda, Yoshida, "Asynchronous distributed monitoring for multiparty session enforcement", TGC 2011. — [TGC 2011 PDF (mrg.cs.ox.ac.uk)](https://mrg.cs.ox.ac.uk/publications/asynchronous-distributed-monitoring-for-multiparty-session-enforcement/TGC_2011.pdf) (authors listed from prior knowledge; the URL was not fetched)
- Hu, Neykova, Yoshida, Demangeon, Honda, "Practical interruptible conversations: distributed dynamic verification with session types and Python", RV 2013 (LNCS 8174). Journal version in Formal Methods in System Design, 2015. It extends Scribble with asynchronously interruptible conversations and gives a Python API in which session-type properties are dynamically verified. It was integrated into the Ocean Observatories Initiative's Python runtime, with little reported overhead. — [Oxford MRG page](https://mrg.cs.ox.ac.uk/publications/practical-interruptible-conversations-distributed-dynamic-verification-with-session-types-and-python/); [HAL](https://hal.archives-ouvertes.fr/hal-01146168)
- Neykova and Yoshida, "How to verify your Python conversations" (book chapter, 2017; earlier arXiv 1312.2704). Neykova, Bocchi, Yoshida, "Timed runtime monitoring for multiparty conversations", Formal Aspects of Computing 2017, adds time constraints to the monitored Python API. — [Oxford MRG](https://mrg.cs.ox.ac.uk/publications/how-to-verify-your-python-conversations/); [FAoC DOI](https://link.springer.com/article/10.1007/s00165-017-0420-8)
- Jia, Gommerstadt, Pfenning, "Monitors and blame assignment for higher-order session types", POPL 2016. Monitoring does not change the behaviour of well-typed processes. When an alarm is raised, the culprit is among a small, specified set of processes. Channels may be passed over channels (higher-order). — [POPL16 PDF](https://www.andrew.cmu.edu/user/liminjia/research/papers/session-blame-popl16.pdf); [TR 2015](https://www.andrew.cmu.edu/user/liminjia/research/papers/session-blame-tr2015.pdf)
- Threat model (Jia/Gommerstadt/Pfenning S&P 2015 poster): all processes are untrusted. The message queues that act as monitors are trusted. — [IEEE S&P 2015 poster](https://www.ieee-security.org/TC/SP2015/posters/paper_64.pdf)
- Gommerstadt, Jia, Pfenning, "Session-typed concurrent contracts", ESOP 2018. Contracts are partial-identity processes that watch bidirectional communication and raise an alarm on violation. Refinement-style contracts can be encoded as monitors, with a blame theorem for that fragment. A journal version in JLAMP 2022 adds a method for verifying that monitors really are partial identities. Gommerstadt's 2019 CMU PhD thesis (CMU-CS-19-119) also covers stateful contracts that session types alone cannot express. — [ESOP18 PDF](https://www.cs.cmu.edu/~fp/papers/esop18.pdf); [JLAMP 2022 PDF](https://www.andrew.cmu.edu/user/liminjia/research/papers/session-journal22.pdf); [Thesis](https://www.csd.cs.cmu.edu/sites/default/files/phd-thesis/CMU-CS-19-119.pdf)

### Inferences
- [prior knowledge, unverified here] In Bocchi et al., a monitor sits between each endpoint and the network. It holds the endpoint's local type as an automaton and drops or ignores messages that do not fit. "Local safety" means a monitored endpoint's visible behaviour conforms to its local type whatever the endpoint does. "Global safety" means a network in which every endpoint is monitored behaves like the global type. Transparency means monitors are invisible to well-typed endpoints (bisimilar to the unmonitored system).
- The guarantee is per-endpoint and compositional. A peer that monitors its own inbound traffic learns only whether the other side's observable messages fit the protocol. Global guarantees need every endpoint to be monitored, which a hostile peer will not accept. For an untrusted counterparty, the useful property is local: "I will never act on an out-of-protocol message."
- What a local monitor cannot detect (inferred from the safety/partial-identity framing; no source text found that states it explicitly):
  - Liveness. A peer that stops replying is indistinguishable from a slow one without timeouts. This links to MAGπ (Q3).
  - Payload semantics beyond types or refinements. A well-formed lie passes the monitor.
  - Internal state that does not show in messages.
  - Whether the peer acted on, or even received, a message after a cut.
  - Collusion or traffic with third parties outside the monitored channel.
- The Pfenning line's partial-identity property matters for hostile peers. The monitor either forwards traffic unchanged or aborts, so adding it cannot change a correct run. Blame says who is at fault when it aborts.

### Gaps
- Exact theorem statements, including whether Bocchi et al.'s monitors drop or reject messages and what "local safety" quantifies over, could not be read from the full text.
- I found no source that explicitly lists "what local monitoring cannot detect". The list above is inference.
- Whether any of these works handle Byzantine or forged-identity peers (rather than buggy ones) is unverified.

## Q2. Affine session types, cancellation and exceptions

### Takeaway
Three approaches dominate:
1. Interactional exceptions (Carbone–Honda–Yoshida 2008; Capecchi–Giachino–Yoshida global escape): a coordinated, structured exit to a handler, usually assuming a reliable, synchronised escape.
2. Affine sessions (Mostrous–Vasconcelos 2014/2018): an explicit `cancel` that behaves like early termination. A peer interacting with a cancelled endpoint raises an exception, and sessions never get stuck.
3. Exceptional asynchronous session types (Fowler–Lindley–Morris–Decova POPL 2019): Mostrous–Vasconcelos-style cancellation added to an asynchronous functional language (Links) with exception handlers.

### Cited Findings
- Carbone, Honda, Yoshida, "Structured interactional exceptions in session types", CONCUR 2008, LNCS 5201:402–417. An interactional generalisation of structured exceptions. Peers can leave the middle of a dialogue and regroup in a coordinated way, and protocol liveness keeps the handling consistent. — [Springer](https://link.springer.com/doi/10.1007/978-3-540-85361-9_32); [Oxford MRG](https://mrg.cs.ox.ac.uk/publications/structured-interactional-exceptions-in-session-types/)
- Capecchi, Giachino, Yoshida, "Global escape in multiparty sessions", MSCS 26(2):156–205, 2016. A global escape is a collection of asynchronous local exceptions. They can be thrown at any stage of communication and to any subset of participants, and they model either computational errors or controlled interruptions. Properties: subject reduction, communication safety, session fidelity, progress. — [Cambridge MSCS](https://www.cambridge.org/core/journals/mathematical-structures-in-computer-science/article/global-escape-in-multiparty-sessions/AE49BE1B7378E10041BB5CCB233556E2); [Capecchi slides](https://www.dcs.gla.ac.uk/~simon/BehaviouralTypes/slides/Capecchi.pdf)
- Mostrous and Vasconcelos, "Affine sessions", COORDINATION 2014. Extended in LMCS 14(4), 2018 (arXiv 1809.02781). Linearity is relaxed to affinity: channels show at most the behaviour their types prescribe. The new action `cancel a` acts as explicit weakening, is transparent to the type system, and supports an error-handling mechanism that simplifies earlier work on exceptions. Sessions never get stuck. Cancellation is "semantically similar to a process that has terminated early". — [LMCS #4973](https://lmcs.episciences.org/4973); [author PDF](https://www.di.fc.ul.pt/~vv/papers/mostrous.vasconcelos_affine-sessions.pdf); [COORDINATION version](https://www.di.fc.ul.pt/~vv/papers/mostrous.vasconcelos_affine-sessions-coordination.pdf); [Springer](https://link.springer.com/chapter/10.1007/978-3-662-43376-8_8)
- Fowler, Lindley, Morris, Decova, "Exceptional asynchronous session types: session types without tiers", PACMPL 3 (POPL 2019), article 28, DOI 10.1145/3290341. This is the first formal integration of asynchronous session types with exception handling in a functional language, implemented in Links. — [POPL 2019 page](https://popl19.sigplan.org/details/POPL-2019-Research-Papers/77/Exceptional-Asynchronous-Session-Types-Session-Types-without-Tiers); [Lindley PDF](https://homepages.inf.ed.ac.uk/slindley/papers/zap.pdf); [extended version](https://jgbm.github.io/pubs/fowler-popl2019-sessions-extended.pdf)
- Mostrous and Vasconcelos are credited as the first proposal of the affine approach to failure handling, and the crash-stop MPST work builds on it. — per search summary of [Barwell et al., LMCS 2025](https://lmcs.episciences.org/15526/pdf)

### Inferences
- [prior knowledge, unverified here] Fowler et al. add `cancel`, `raise` and `try L as x in M otherwise N`. Cancelling an endpoint, or dropping it during exception unwinding, produces a "zapper thread" that cancels the session endpoints in scope. A receive from an endpoint whose peer is cancelled raises an exception. A send to a cancelled peer is allowed and the message is discarded. They prove preservation, progress, confluence and (for a fragment) termination. Because send is non-blocking, the sender cannot tell whether a message was consumed before the peer was cancelled.
- The affine/exceptional line models cancellation by either side: whoever cancels, the other side observes it at its next receive. These works do not seem to carry a typed "reason" payload for failure. Failure with a reason is closer to the interactional-exceptions line, where the handler branch can carry data, or to an explicit protocol branch.
- Interactional exceptions need coordinated agreement to move to the handler. In an asynchronous, failure-prone network this is a consensus-like step. The affine approach avoids it by making cancellation a local, one-way fact.

### Gaps
- No full text was read, so the zapper-thread mechanics and the exact property list for Fowler et al. are from memory.
- I did not verify whether any of these calculi type a failure reason (an error payload) on cancellation.

## Q3. Crash-stop and fault-tolerant MPST; unreliable communication

### Takeaway
There are two families:
- Crash-stop MPST (Viering et al. ESOP 2018; Barwell–Scalas–Yoshida–Zhou CONCUR 2022; Barwell–Hou–Yoshida–Zhou LMCS 2025; Teatrino ECOOP 2023). These add crash-handling branches and optional per-role reliability assumptions, and keep safety, deadlock freedom and liveness under crashes.
- Unreliable-link models (Adameit–Peters–Nestmann; Peters–Nestmann–Wagner FTMPST; Le Brun–Dardha MAGπ). These model message loss, delay and reordering through optional blocks, failure patterns or non-deterministic timeouts.

MAGπ makes the key epistemic point: a lost message and a delayed one are indistinguishable, so failure is an assumption made by timeout, not an observed fact.

### Cited Findings
- Viering, Chen, Eugster, Hu, Ziarek, "A typing discipline for statically verified crash failure handling in distributed systems", ESOP 2018, LNCS 10801:799–826. It formalises crash-failure handling in asynchronous systems with a lightweight coordinator modelled on ZooKeeper/Chubby. Its MPST-based typing has explicit failure handling and proves subject reduction and progress in the presence of failures. — [Springer](https://link.springer.com/chapter/10.1007/978-3-319-89884-1_28); [USI page](https://swystems.usi.ch/publication/viering-cehz-18/)
- Viering, Hu, Eugster, Ziarek, "A multiparty session typing discipline for fault-tolerant event-driven distributed programming", PACMPL (OOPSLA 2021), article 124. — [ACM DL](https://dl.acm.org/doi/10.1145/3485501)
- Barwell, Scalas, Yoshida, Zhou, "Generalised multiparty session types with crash-stop failures", CONCUR 2022, LIPIcs 243 (arXiv 2207.02015). Crashes are modelled semantically in a generalised MPST system parametric on a behavioural safety property. It covers the range from fully reliable to fully unreliable via optional reliability assumptions (some peers can be declared never to crash). It proves type safety and protocol conformance under crash-stop failures, and verifies with mCRL2. — [Dagstuhl](https://drops.dagstuhl.de/opus/volltexte/2022/17098/); [arXiv](https://arxiv.org/abs/2207.02015)
- Barwell, Hou, Yoshida, Zhou, "Crash-stop failures in asynchronous multiparty session types", LMCS 21(2), 2025 (arXiv 2311.11851). Processes may crash arbitrarily and stop interacting. Types and processes have crash-handling branches. Guarantees: deadlock freedom, protocol conformance and liveness of well-typed processes, even with crashes. — [LMCS](https://lmcs.episciences.org/15526); [arXiv](https://arxiv.org/abs/2311.11851v6)
- Barwell, Hou, Yoshida, Zhou, "Designing asynchronous multiparty protocols with crash-stop failures", ECOOP 2023, LIPIcs 263. The Teatrino toolchain extends Scribble and generates Scala/Effpi code with crash-stop behaviour. — [Dagstuhl PDF](https://drops.dagstuhl.de/storage/00lipics/lipics-vol263-ecoop2023/LIPIcs.ECOOP.2023.1/LIPIcs.ECOOP.2023.1.pdf)
- Adameit, Peters, Nestmann, "Session types for link failures" (FORTE 2017; extended TR arXiv 1607.07286). Optional blocks in session types mark chunks of communication that may fail. Running example: rotating-coordinator consensus. — [arXiv 1607.07286](https://www.arxiv.org/pdf/1607.07286) (exact title and venue from prior knowledge; the search snippet confirms authors, link failures and optional blocks)
- Peters, Nestmann, Wagner, "Fault-tolerant multiparty session types" (FTMPST), FORTE 2022 and LMCS 2023 (arXiv 2204.07728). Covers unreliable communication and process crashes. Failure patterns in the semantics can model failure detectors or system requirements, e.g. deciding whether a reception can be skipped. — [arXiv 2204.07728](https://arxiv.org/pdf/2204.07728)
- Le Brun and Dardha, "MAGπ: Types for failure-prone communication", ESOP 2023 (arXiv 2301.10827). A multiparty, asynchronous, generalised π-calculus with timeouts. It covers non-Byzantine faults: message loss, delay and reordering, crash and link failures, and network partitions. Typing guarantees that every failure-prone communication has a timeout branch. Failure is modelled as an assumption via non-deterministic timeouts, because a dropped message cannot be told apart from a delayed one. — [Springer](https://link.springer.com/chapter/10.1007/978-3-031-30044-8_14); [arXiv](https://www.arxiv.org/pdf/2301.10827); [extended PDF](https://www.dcs.gla.ac.uk/~ornela/publications/LBD23-Extended.pdf)
- Le Brun and Dardha, "MAGπ!: The role of replication in typing failure-prone communication" (arXiv 2404.16213, 2024). Adds replication for always-available servers so that servers can offload failure handling to clients. It describes the earlier requirement as unnecessarily strict. — [arXiv](https://arxiv.org/abs/2404.16213); [Glasgow eprint](https://eprints.gla.ac.uk/324370/2/324370.pdf)
- A 2025 follow-up, "Multiparty session types with a bang!" (Le Brun, Fowler?, Dardha; file LBFD25). — [Glasgow PDF](https://www.dcs.gla.ac.uk/~ornela/publications/LBFD25.pdf) (authors and venue not verified)
- "Fault-tolerant multiparty session types with global escape loops" (arXiv 2510.24203, 2025). Appeared in search; not read. — [arXiv](https://arxiv.org/pdf/2510.24203)

### Inferences
- [prior knowledge, unverified here] Barwell et al. assume crash detection is perfect (a receiver waiting on a crashed peer is eventually and reliably told so) and crash-stop rather than crash-recover. Messages already sent by a peer that later crashes can still be received. A receive from a crashed peer with an empty queue moves to the `crash` branch. This "perfect failure detector" assumption is what MAGπ drops in favour of timeouts.
- For an internet P2P tunnel, MAGπ's model is the realistic one. Loss and crash cannot be told apart, so every receive needs a timeout/abandon branch. A crash-stop typing that relies on reliable detection over-promises.
- None of the found crash-stop works model crash-recover with state (a peer coming back). "Crash" means the role is gone for the rest of the session.

### Gaps
- Exact crash-detection assumptions and the treatment of in-flight messages in Barwell et al. could not be verified (full text unreachable).
- I could not confirm the venue of Adameit et al. (FORTE 2017?) or the authors and venue of LBFD25 and arXiv 2510.24203.

## Q4. Session resumption, reconnection, sessions surviving transport failure

### Takeaway
I found no session-types paper that types resumption of the same session over a new transport after a permanent connection loss. The closest formal work is protocol-induced recovery: Neykova and Yoshida, "Let it recover" (CC 2017). It uses MPST causality to compute a safe global state from which crashed Erlang processes are restarted. Otherwise, resumption is handled by engineering mechanisms outside session-type theory (TLS/DTLS session resumption, reconnect tokens).

### Cited Findings
- Neykova and Yoshida, "Let it recover: multiparty protocol-induced recovery", CC 2017 (ACM, pp. 98–108; Imperial TR DTRS16-10). A static analysis based on MPST computes a safe global state from which a system of interacting processes is recovered. The recovered system is free from deadlocks, orphan messages and reception errors. An Erlang runtime restarts failed processes and their dependencies, and outperforms Erlang's static supervision strategies when part of a protocol can be safely recovered. — [Oxford MRG](https://mrg.cs.ox.ac.uk/publications/let-it-recover-multiparty-protocol-induced-recovery/); [Imperial TR](https://www.doc.ic.ac.uk/research/technicalreports/2016/DTRS16-10.pdf); [CC 2017](https://conf.researchr.org/details/CC-2017/CC-2017-papers/13/Let-It-Recover-Multiparty-Protocol-Induced-Recovery)
- A search for session-types reconnection/resumption returned only engineering material. It says transport recovery is distinct from session recovery, session identity should outlive the connection (reconnect tokens, grace windows), and TLS/DTLS resumption lets a client continue an earlier session state after disconnection. — [Ably blog](https://ably.com/blog/websocket-reconnection-timeouts-ai-agents); [DTLS resumption, arXiv 1910.03281](https://arxiv.org/pdf/1910.03281)

### Inferences
- "Let it recover" relies on a centralised, trusted runtime that knows global state. That does not carry over to two mutually distrustful peers. Its idea of rolling back to a causally safe checkpoint fits a resumption design only if both peers can agree on the checkpoint.
- A defensible design for a peer protocol: treat a permanent transport loss as affine cancellation of the session (Q2). Any "resumption" is then a new session whose opening exchange reconciles state. This is consistent with how the literature models failure, but no source here prescribes it.

### Gaps
- No formal session-type treatment of reconnection or resumption was found. That may be a real gap in the literature or a limit of search-only access. Candidate terms for further search: "session delegation after failure", "checkpointing session types", "reversible session types" (Tiezzi/Yoshida; Mezzina), "rollback recovery choreographies". Reversible session types were not covered here.

## Q5. Two generals uncertainty (did the peer act on my last message?)

### Takeaway
No source found names the two generals problem explicitly. The literature handles the uncertainty structurally instead:
- Asynchronous sends are fire-and-forget, so a sender never knows if the message was consumed. Fowler et al. discard messages sent to cancelled endpoints; affine sessions treat cancellation like early termination.
- MAGπ concedes that loss and delay are indistinguishable and forces a timeout branch.
- Crash-stop MPST sidesteps the issue with reliability or perfect-detection assumptions.
- Coordinated exits (interactional exceptions, Viering et al.'s coordinator) push agreement into a trusted coordinator.

### Cited Findings
- MAGπ models failure as an assumption via non-deterministic timeouts, because dropped and delayed messages are indistinguishable. — [arXiv 2301.10827](https://www.arxiv.org/pdf/2301.10827)
- Viering et al. assume a lightweight coordinator in the image of ZooKeeper/Chubby for crash handling. — [Springer ESOP 2018](https://link.springer.com/chapter/10.1007/978-3-319-89884-1_28)
- Barwell et al. allow optional reliability assumptions declaring that some peers never crash. — [arXiv 2207.02015](https://arxiv.org/abs/2207.02015)
- Cancellation is semantically similar to early termination (affine sessions). — [LMCS #4973](https://lmcs.episciences.org/4973)

### Inferences
- The guarantee that survives across these works: after an abnormal end, each side has a well-defined local state (a handler or timeout branch) and never gets stuck. No theory gives both sides common knowledge of how far the other got. A protocol needing that must make the last message idempotent, or make its effect verifiable later (for example, by a proof carried in the next session's opening). Neither option is drawn from the literature.
- Local monitoring (Q1) and failure typing are complementary. A monitor turns a hostile peer's off-protocol message into a local abort, and that abort is exactly an affine cancellation or crash branch from the honest side's point of view.

### Gaps
- I found no paper that explicitly discusses the two generals problem or common knowledge in session types. Search access was limited, so this absence is weak evidence.
