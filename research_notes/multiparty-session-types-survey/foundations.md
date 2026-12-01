# Foundations of multiparty and binary session types (as they bear on a two-peer, protocol-as-state-machine library)

Method note: these are full-text-free notes. WebFetch was refused for arxiv.org, mrg.cs.ox.ac.uk, cs.rhul.ac.uk and cs.nyu.edu because those hosts are not in the session's allowed network. Each "Cited Findings" bullet below is backed by a search-result abstract or metadata for a primary source. Anything that rests on the researcher's background knowledge of the literature is marked **[unverified]** and must not be quoted as established without checking it against the full text. To recheck against full texts, allow arxiv.org and mrg.cs.ox.ac.uk.

Library model assumed throughout: both peers hold an identical protocol state machine. Each peer advances its own position from local evidence, so the two positions can differ while messages are in flight. A protocol is accepted only if an end is reachable from every state. The setting is two parties over one reliable, ordered (FIFO) channel.

## 1. Global types, projection, local types: what is projectable and what projection guarantees

### Takeaway
A global type describes the whole conversation. Projection maps it to one local type (an endpoint state machine) per role. Projection is partial: it is defined only when every role that is not involved in a choice can either behave the same on all branches or tell the branches apart. Plain merge, full merge and the newer automata-based or "generalised" projections accept progressively more global types. When projection succeeds, the classical theorems give communication safety, session fidelity and progress for a single session. With exactly two roles there is no third party, so merging never arises: projection is defined for every well-formed two-party global type, and the two projections are dual.

### Cited Findings
- Honda, Yoshida, Carbone, "Multiparty Asynchronous Session Types", POPL 2008, pp. 273–284, with a journal version in JACM 2016 (doi 10.1145/2827695). The paper extends binary session types to n-party asynchronous sessions. It establishes communication safety, progress and session fidelity for "general n-party asynchronous interactions" — [MRG Oxford listing](https://mrg.cs.ox.ac.uk/publications/multiparty-asynchronous-session-types/); [POPL 2008 PDF](https://www.doc.ic.ac.uk/~yoshida/multiparty/multiparty.pdf); [Imperial TR DTR07-5](https://spiral.imperial.ac.uk/handle/10044/1/95381); [JACM DOI](https://www.doi.org/10.1145/2827695)
- A 2025 ECOOP paper mechanises subject reduction for the asynchronous MPST theory in Coq. It names the JACM version as its source and notes that "most correctness results in MPST theory rely on paper proofs" — [ECOOP 2025, LIPIcs 333, paper 31](https://drops.dagstuhl.de/storage/00lipics/lipics-vol333-ecoop2025/LIPIcs.ECOOP.2025.31/LIPIcs.ECOOP.2025.31.pdf)
- Full merging accepts more global types than plain merging. Earlier soundness proofs relied on an invariance property that holds under plain merging but fails under full merging. Yoshida and Hou state that "although both the theorem and the projection algorithm under full merging remain correct, the existing proofs are unsound in the general setting with full merging" — [Yoshida & Hou, "Less is More Revisited", arXiv 2402.16741](https://arxiv.org/pdf/2402.16741)
- Yoshida and Hou define an association relation G ⊑s Γ, which relates a global type to a set of local types up to subtyping. They prove a sound and complete correspondence between the semantics of global types and of local types with respect to this relation. Version 4 of the paper (Feb 2026) thanks Jake Masters and Zeying Peng for finding issues in earlier versions of the proofs — [arXiv 2402.16741](https://arxiv.org/abs/2402.16741v3)
- Generalised projection: Majumdar, Mukund, Stutz, Zufferey, "Generalising Projection in Asynchronous Multiparty Session Types", CONCUR 2021 (LIPIcs 203, 35:1–35:24). The projection tracks causality between messages, and its soundness proof uses techniques from message sequence charts. It accepts patterns that standard projection rejects, such as load balancing — [Dagstuhl LIPIcs](https://drops.dagstuhl.de/opus/volltexte/2021/14412/); [arXiv 2107.03984](https://arxiv.org/abs/2107.03984v1). The page numbers differ between arXiv, the author's page and Dagstuhl; Dagstuhl's 35:1–35:24 is treated as authoritative.
- Complete projection: Li, Stutz, Wies, Zufferey, "Complete Multiparty Session Type Projection with Automata", CAV 2023 (LNCS, pp. 350–373). The projection is sound, complete and efficient. It separates synthesis, done by standard automata constructions, from the implementability check. Implementability is PSPACE-complete, improving on an earlier EXPSPACE procedure — [Springer](https://link.springer.com/chapter/10.1007/978-3-031-37709-9_17); [arXiv 2305.17079](https://arxiv.org/html/2305.17079v3); [Stutz PhD thesis, RPTU 2023](https://kluedo.ub.rptu.de/files/8077/Doctoral-Thesis-Felix-Stutz.pdf)

### Inferences
- **[unverified]** How projection works: a global type is built from `p→q:{l_i(S_i).G_i}`, recursion `μt.G` / `t`, and `end`. Projecting onto p gives an internal choice (send), onto q an external choice (receive), and onto any other role r a *merge* of the projections of the branches.
  - **Plain merge** (HYC 2008) requires r's projections to be identical on every branch.
  - **Full merge** (Deniélou, Yoshida and others, around 2011–2013) lets r's projections differ, provided they are external choices with distinct labels, so r learns the branch from the first message it receives.
  - **Coinductive projection** (e.g. Ghilezan, Jakšić, Pantović, Scalas, Yoshida, "Precise subtyping for synchronous multiparty sessions", JLAMP 2019) projects the infinite unfolding (the regular tree) instead of the syntax.
- For this library: with exactly two peers there is no r, so merge, full merge and generalised projection all collapse to the same thing. The library's "both peers hold the same state machine" is a global type, and each peer's "own position" is its projection. These are the same automaton with send and receive swapped (duality). The extra machinery in multiparty projection exists only to handle third parties who are not told about a choice.
- "Projectable" in the multiparty sense corresponds to two conditions in the two-party case:
  - each choice is made by exactly one side, the sender (sender-driven / directed choice);
  - the receiver can tell the branches apart by label (deterministic).

  A protocol state in which both peers may send first is the main way a two-party global type fails to fit the classical framework (see section 5).

### Gaps
- The exact definitions of plain and full merge, and the projection theorem from JACM 2016, could not be checked against the full text.
- The coinductive projection citation (Ghilezan et al.) is from background knowledge and was not confirmed by search.

## 2. Known flaws in the original results and the current accepted formulation

### Takeaway
Scalas and Yoshida (POPL 2019) showed that classic MPST has only a limited subject reduction property, and that this limitation had produced flawed type-safety proofs in prior work, notably where full merging and recursion are involved. They replaced "the context must be a projection of a global type" with "the typing context satisfies a behavioural property φ" (safety, deadlock-freedom, liveness, ...). Yoshida and Hou (2024–2026) later argued that projection with mergeability is still sound, and that only the proofs were broken. They gave a new proof via an association relation, and they also corrected the 2019 paper's liveness definition, which could hold vacuously. Binary session types had their own earlier subject-reduction failures, repaired in 2006–2007.

### Cited Findings
- Scalas & Yoshida, "Less is More: Multiparty Session Types Revisited", POPL 2019 (PACMPL, doi 10.1145/3290343). Classic MPST "have a limited subject reduction property", whose restrictions "are easy to overlook" and "have led to flawed type safety proofs". The paper proposes a generalised theory with no requirement for global types or binary duality, which "removes such restrictions and fixes such flaws" — [Imperial TR DTRS18-6](https://www.doc.ic.ac.uk/research/technicalreports/2018/DTRS18-6.pdf); [Aston repository](https://publications.aston.ac.uk/id/eprint/39287); [Imperial Spiral](https://spiral.imperial.ac.uk/entities/publication/2c4da6f0-89b8-4212-ba4c-8ae9be464fd1)
- In the same paper, typing-context properties are used to "ensure decidability of type checking, and statically guarantee that processes enjoy deadlock-freedom and liveness at run-time". These properties "can be expressed in modal µ-calculus, and verified with well-established tools" — [search abstract, DTRS18-6](https://www.doc.ic.ac.uk/research/technicalreports/2018/DTRS18-6.pdf). The mCRL2 tool is not named in the snippets seen.
- Yoshida & Hou, "Less is More Revisited" (arXiv 2402.16741, v4 Feb 2026). Scalas and Yoshida "discovered that the proofs of type safety in the literature which use the end-point projection with mergeability are flawed". Yoshida and Hou say this was misread as "end-point projection with mergeability is unsound", and they give a new proof technique based on the association relation. They also correct the 2019 liveness definition, because "the original version can hold vacuously, despite the absence of any communication" — [arXiv 2402.16741](https://arxiv.org/pdf/2402.16741v4); [search summary](https://arxiv.org/abs/2402.16741?context=cs)
- Pischke & Yoshida, "Top-down = Bottom-up: Sound and Complete Characterisations of Liveness by Multiparty Global Protocols" (arXiv 2607.21489, 2026). Using precise subtyping in subsumption, top-down typing (global type plus projection) gives "exactly the same typability" as bottom-up typing for live sessions. This negates the belief that top-down is strictly less expressive. Their toolchain evaluation suggests top-down is more efficient — [arXiv 2607.21489](https://arxiv.org/abs/2607.21489); [Oxford CS listing](https://www.cs.ox.ac.uk/publications/publication16830-abstract.html). This is a recent preprint; only the abstract was seen and peer-review status was not checked.
- Binary precedent: Vasconcelos & Yoshida (report, 2006) state that some published session typing systems later failed subject reduction and type safety. They proved those theorems for the Honda–Vasconcelos–Kubo ESOP'98 system, which extends Honda's first session typing system and allows higher-order session communication — [search result via Kyoto repository / ESOP'98 records](https://repository.kulib.kyoto-u.ac.jp/dspace/bitstream/2433/83703/1/0851-06.pdf); [HVK ESOP'98, LNCS 1381](https://link.springer.com/doi/10.1007/BFb0053567)

### Inferences
- Current accepted formulation, as a synthesis: there are two equally respectable routes.
  1. **Top-down:** a global type is projected (with mergeability, or with a complete or automata projection), and soundness is proved through an association relation up to subtyping (Yoshida & Hou).
  2. **Bottom-up:** local types are checked directly for a decidable property φ such as safety, deadlock-freedom or liveness (Scalas & Yoshida 2019), for example by model checking.

  Pischke & Yoshida (2026) claim the two accept the same live sessions.
- **[unverified]** The 2019 paper's headline counterexample involves a global type in which full merging plus recursion yields a projected context that, after a reduction step, is no longer the projection of any global type. As a result, "context is a projection" is not preserved by reduction, which breaks the subject-reduction step in earlier proofs. Confirm the exact example in the full text.
- For this library: it never types processes. It checks one protocol automaton and runs the two ends. The flaw that matters for the library is therefore not the subject-reduction bug in the calculus. It is the lesson that **the invariant must be stated about the pair (position A, position B, in-flight messages), not just "each side is at a state of the shared machine"**. That is exactly Yoshida and Hou's association relation, simplified to two parties.

### Gaps
- No full text was read for any of the POPL 2019, JACM 2016 or 2402.16741 papers. The precise counterexamples and the corrected liveness definition were not extracted.
- The Vasconcelos & Yoshida report's exact title and venue (believed to be "Language Primitives and Type Discipline for Structured Communication-Based Programming Revisited", SecReT 2006 / ENTCS 171, 2007) are **[unverified]** from search.

## 3. CFSMs, multiparty compatibility, and bottom-up vs top-down

### Takeaway
Communicating finite-state machines (CFSMs) are the standard semantic model of local types: finite automata connected by unbounded FIFO queues. Brand & Zafiropulo (1983) showed that the key safety properties, including deadlock and unspecified reception, are undecidable for general CFSMs. Session type theory sidesteps this by restricting the class of machines. Deniélou & Yoshida (ICALP 2013) showed that "multiparty compatibility" is decidable. They showed that it generalises binary duality and that it exactly characterises machines that are projections of a global type, from which a global type can be synthesised. That is the bridge between the bottom-up and top-down approaches.

### Cited Findings
- Brand & Zafiropulo, "On Communicating Finite-State Machines", JACM 30(2):323–342, April 1983 (doi 10.1145/322374.322380). The paper introduced the CFSM model, which is used to detect protocol design errors such as unboundedness, deadlocks and unspecified receptions. Verifying these properties "cannot be automated for general collections of communicating finite state machines connected by unbounded queues", and there is no algorithm to decide deadlock-freedom — [Wikipedia: Communicating finite-state machine](https://en.wikipedia.org/wiki/Communicating_finite-state_machine); [Pachl, "Reachability problems for communicating finite state machines", arXiv cs/0306121](https://ar5iv.labs.arxiv.org/html/cs/0306121); [IBM listing](https://researcher.watson.ibm.com/publications/on-communicating-finite-state-machines)
- Gouda & Yu (1984) restate the result: "Brand and Zafiropulo have shown that the analysis approach is undecidable in general". No algorithm can decide whether two communicating machines satisfy progress properties, but special classes are decidable. Separately, the progress problem for two machines over one-directional channels is decidable, in polynomial time, for "a reasonable class" of machines (Gouda et al., around 1980–84; Rosier & Gouda 1983 report "Deciding Progress for a Class of Communicating Finite State Machines") — [Gouda & Yu 1984 PDF](https://www.site.uottawa.ca/~bochmann/ELG7187C/CourseNotes/Literature/Gouda-Yu%201984.pdf); [Wikipedia](https://en.wikipedia.org/wiki/Communicating_finite-state_machine)
- Synchronizability of CFSMs is itself undecidable — [Finkel & Lozes, arXiv 1702.07213](https://arxiv.org/pdf/1702.07213). Title only seen.
- Deniélou & Yoshida, "Multiparty Compatibility in Communicating Automata: Characterisation and Synthesis of Global Session Types", ICALP 2013, LNCS 7966, pp. 174–186 (doi 10.1007/978-3-642-39212-2_18). Global and local types are given LTS semantics over unbounded asynchronous FIFO channels, and a class of CFSMs corresponds exactly to the projected local types. Multiparty compatibility generalises binary duality, because pairwise views alone cannot reconstruct a multiparty conversation. It is decidable: if it holds from every 1-bounded reachable state, a well-formed global type can be synthesised — [Springer](https://link.springer.com/10.1007/978-3-642-39212-2_18); [MRG listing](https://mrg.cs.ox.ac.uk/publications/multiparty-compatibility-in-communicating-automata-characterisation-and-synthesis-of-global-session-types/); [Imperial TR DTR13-5](https://spiral.imperial.ac.uk/bitstream/10044/1/95055/2/DTR13-5.pdf)
- The longer TR version identifies three classes of CFSMs that correspond exactly to the projected local types of three different MPST theories — [Deniélou's page / full version](https://www.cs.rhul.ac.uk/~malo/paper/msa-as-communicating-automata.html)
- Pischke & Yoshida (2026) report that top-down and bottom-up accept the same live sessions (see section 2) — [arXiv 2607.21489](https://arxiv.org/abs/2607.21489)

### Inferences
- **[unverified]** In Deniélou–Yoshida, the CFSMs considered are "basic": deterministic, directed (each state is all-send to one peer or all-receive from one peer), and without mixed states. Under these conditions, multiparty compatibility implies safety: no orphan messages, no unspecified receptions, and no deadlock. With two machines, multiparty compatibility reduces to the classical notion of *compatible* (dual) machines from the protocol-verification literature.
- **[unverified]** For two machines, half-duplex systems (Cécé & Finkel, Information and Computation 2005) have decidable reachability. These are systems where at most one direction carries messages at a time. A protocol in which the peers strictly alternate turns, or in which every state has a single sender, is half-duplex in this sense.
- For this library: "both peers hold the identical machine" already gives duality by construction, so the bottom-up check reduces to checking a single automaton. Asynchrony, meaning positions that differ while messages are in flight, is safe with no extra check provided both of the following hold:
  1. each state has a unique sender;
  2. each receive state is deterministic on labels.

  Under those two conditions, the receiver's position always lags the sender's along the same path, and the FIFO queue contains exactly the labels on that path segment. **[unverified]** This is the 1-bounded / half-duplex intuition, not a cited theorem.

### Gaps
- The full statements of the safety theorems for multiparty compatibility could not be read.
- The Cécé & Finkel half-duplex result was not confirmed by search.

## 4. Which property is "an end can be reached from every state", how it is checked, and decidability

### Takeaway
"From every reachable state, an end state is reachable" is not the MPST "progress" property. MPST progress means that no well-typed process gets stuck on a pending communication: every input is eventually satisfied and every output is eventually consumed. It is also not termination, since infinite loops are still allowed. It is the CTL property AG EF end, known in other communities as "option to complete" (workflow-net soundness) or *weak termination*. Combined with fairness it gives *fair termination* (Ciccone & Padovani). For a finite-state protocol automaton with recursion, it is decidable in linear time by backward reachability from the end states. In MPST terms it implies deadlock-freedom of the global automaton, but it neither implies nor is implied by asynchronous liveness of the deployed ends unless asynchrony is restricted as in section 3.

### Cited Findings
- Scalas & Yoshida (2019) define a hierarchy of typing-context properties: safety, deadlock-freedom, and liveness variants. These are decidable for finite-state contexts and expressible in the modal μ-calculus — [DTRS18-6](https://www.doc.ic.ac.uk/research/technicalreports/2018/DTRS18-6.pdf)
- The 2019 liveness definition was later found to "hold vacuously, despite the absence of any communication" and was corrected — [Yoshida & Hou, arXiv 2402.16741](https://arxiv.org/pdf/2402.16741v4)
- HYC 2008 / JACM 2016 progress is stated for a single session under the typing discipline — [MRG listing](https://mrg.cs.ox.ac.uk/publications/multiparty-asynchronous-session-types/)
- Deadlock-freedom for general CFSMs with unbounded queues is undecidable — [Pachl](https://ar5iv.labs.arxiv.org/html/cs/0306121)
- Implementability of a global type (fidelity plus deadlock freedom for the projected CFSMs) is PSPACE-complete in the complete-projection setting — [Li et al., CAV 2023](https://arxiv.org/html/2305.17079v3)

### Inferences
Definitions, as commonly used. These are **[unverified]** against exact paper wording:
- **Safety:** no communication mismatch. A message is never received in a state that cannot accept it ("unspecified reception"), and labels and payload types match.
- **Deadlock-freedom:** every reachable stuck configuration is the end (all ends terminated, queues empty).
- **Progress (MPST):** every pending input and output is eventually matched, possibly up to interleaving with other sessions.
- **Liveness:** every pending input and output is eventually fired on every fair path.
- **Termination:** all paths finish.
- **Weak / fair termination:** from every reachable state, the end is reachable. Under fairness, the end is then eventually reached (Ciccone & Padovani, "Fair termination of binary sessions", POPL 2022; **[unverified]**).

Relationships:
- "End reachable from every state" (AG EF end) implies deadlock-freedom, because the only sink states are ends.
- It rules out "livelock" cycles with no exit.
- It does not force termination: `μt. (continue.t + stop.end)` is accepted.
- Under a fairness assumption (a choice repeated infinitely often is eventually taken), it gives fair termination.

Decidability for a finite automaton with recursion:
- Compute the set of states that can reach `end` by backward BFS. Accept if and only if every reachable state is in that set. This is O(|states| + |transitions|).
- This check is on the *global/shared* automaton. Transferring it to the running asynchronous system needs the section 3 conditions (unique sender per state, deterministic receives, FIFO). Under those conditions, every asynchronous configuration is "sender ahead of receiver on one global path", and the end of the global path is reachable in the asynchronous system by draining the queue.
- **[unverified]** Without those conditions the transfer can fail. For example, in a mixed state where both may send, the peers can diverge onto different branches. This is undecidable in general (Brand–Zafiropulo).

### Gaps
- Exact property names and definitions in Scalas–Yoshida (2019) and the corrected liveness definition could not be quoted from the full text.
- The Ciccone & Padovani fair termination work (POPL 2022) was not confirmed by search.
- No source found that names "AG EF end" in an MPST paper. The mapping to "weak termination" / "option to complete" is the researcher's inference.

## 5. Two-party specifics: duality, binary session types, subtyping

### Takeaway
Binary session types predate MPST. In the two-party case, duality replaces projection and merging, and compatibility checking reduces to "the other side is my dual" (or a subtype of my dual). Subtyping, introduced by Gay & Hole (2005), allows a server upgrade to add branches it accepts or remove choices it makes without breaking clients. For one session over one ordered channel, the classical binary theorems give safety and fidelity. Deadlock-freedom across several *interleaved* binary sessions needs extra machinery (e.g. linear-logic-based or priority-based systems), but a library running one conversation per channel does not hit that case.

### Cited Findings
- Honda, Vasconcelos, Kubo, "Language Primitives and Type Discipline for Structured Communication-Based Programming", ESOP 1998, LNCS 1381. The paper introduces constructs and a type discipline "as a foundation of structured communication-based concurrent programming", subsuming method invocation and rendezvous. It extends Honda's first session typing system — [Springer](https://link.springer.com/doi/10.1007/BFb0053567); [CORE PDF](https://core.ac.uk/download/32330599.pdf)
- Some early binary session systems failed subject reduction and type safety, and these were later re-proved for the ESOP'98 system (Vasconcelos & Yoshida) — [Kyoto repository](https://repository.kulib.kyoto-u.ac.jp/dspace/bitstream/2433/83703/1/0851-06.pdf)
- Gay & Hole, "Subtyping for Session Types in the Pi Calculus", Acta Informatica 42:191–225, 2005 (doi 10.1007/s00236-005-0177-z). The subtyping extends Pierce–Sangiorgi π-calculus subtyping to session constructors. Its main application is to "allow certain kinds of server upgrades, which alter the protocol and hence its session type, to be made without removing existing clients" — [Crossref](https://api.crossref.org/works/10.1007%2FS00236-005-0177-Z); [Glasgow TR-2003-131](https://www.dcs.gla.ac.uk/~simon/publications/TR-2003-131.pdf)
- The worst-case complexity of Gay–Hole and other binary subtyping algorithms is analysed in arXiv 2404.05480 ("Three Subtyping Algorithms for Binary Session Types and their Complexity Analyses") — [arXiv 2404.05480](https://arxiv.org/pdf/2404.05480)
- Different papers use opposite directions for the subtyping relation (Gay–Hole versus "process-oriented" conventions) — [Horne & Padovani, EPTCS 2023](https://strathprints.strath.ac.uk/87706/1/Horne-Padovani-EPTCS-2023-A-logical-account-of-subtyping-for-session-types.pdf)

### Inferences
- **[unverified]** Honda (1993), "Types for Dyadic Interaction", CONCUR'93, LNCS 715, is the first session type paper. The search did not surface it, but the ESOP'98 paper calls itself an extension of "the first session typing system" by Honda.
- **[unverified]** In two-party, asynchronous, FIFO settings, *asynchronous* subtyping lets a peer send ahead of what it receives. Asynchronous subtyping was shown to be undecidable (Bravetti, Carbone, Zavattaro, 2017/2018; Lange & Yoshida, 2017). Synchronous Gay–Hole subtyping is decidable.
- What simplifies for this library:
  1. No merge or projection definability problem; dual = mirror with send and receive swapped.
  2. Multiparty compatibility reduces to duality.
  3. One FIFO channel, so there are no cross-channel reorderings, which are the source of most multiparty asynchrony complications.
  4. If each state has exactly one sending side, the only possible discrepancy between peers is "receiver lags sender by the queue contents". That discrepancy is exactly the "positions may differ while messages are in flight" behaviour.
- What does not simplify:
  - Mixed choice, where both peers may send in the same state, breaks the guarantees. Either forbid it, or resolve it by a protocol-level tie-break; it is not covered by classical binary theory.
  - Many concurrent conversations sharing resources reintroduce cross-session deadlock. Binary session types guarantee only within-session properties unless extended.
- Library-relevant guarantee summary, with these assumptions: one reliable, ordered channel; a deterministic shared automaton; unique sender per state; and every reachable state can reach end.
  - **Safety:** no unexpected message.
  - **Fidelity:** the trace follows the protocol.
  - **Deadlock-freedom:** a stuck configuration means both are at end with an empty queue.
  - **Fair termination:** with fair choices.
  - **Not guaranteed:** termination (loops allowed), and liveness under unfair schedulers or peer crashes. Crashes are outside the classical model.

### Gaps
- The Honda 1993 CONCUR citation was not retrieved by search.
- The asynchronous subtyping undecidability results were not verified in this session.
- Hüttel et al., "Foundations of Session Types and Behavioural Contracts" (ACM Computing Surveys 49(1), 2016), and the Yoshida–Gheri tutorial were not retrieved. The survey-level framing above is not checked against them.
