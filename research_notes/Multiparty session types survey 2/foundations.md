# Foundations of multiparty and binary session types: global types, projection, CFSMs, and what is guaranteed

Scope and reading status (please read before using these notes):
- **Read in full text by me** (extracted from PDF, sections quoted below): Scalas and Yoshida, "Less Is More: Multiparty Session Types Revisited", POPL 2019, author preprint ([LiM](https://mrg.cs.ox.ac.uk/publications/less-is-more-multiparty-session-types-revisited/preprint.pdf)); Hou, Yoshida and Kuhn, "Less is More Revisited: Association with Global Protocols and Multiparty Sessions", arXiv 2402.16741 **v6, 22 May 2026** ([LiMR](https://arxiv.org/abs/2402.16741)). Note that the current version adds a third author, Iona Kuhn, and the full title is longer than the one in the assignment. Deniélou and Yoshida, "Multiparty Compatibility in Communicating Automata", ICALP 2013, arXiv 1304.1902 ([DY13](https://arxiv.org/abs/1304.1902)). Lange and Yoshida, "Verifying Asynchronous Interactions via Communicating Session Automata", CAV 2019, arXiv 1901.09606 ([LY19](https://arxiv.org/abs/1901.09606)). Majumdar, Mukund, Stutz and Zufferey, "Generalising Projection in Asynchronous MPST", CONCUR 2021, arXiv 2107.03984 ([MMSZ21](https://arxiv.org/abs/2107.03984)). Li, Stutz, Wies and Zufferey, "Complete Multiparty Session Type Projection with Automata", CAV 2023, arXiv 2305.17079v3 ([LSWZ23](https://arxiv.org/abs/2305.17079)). Di Giusto, Laversa and Lozes, "Towards Generalised Half-Duplex Systems", ICE 2021, arXiv 2110.00145 ([DLL21](https://arxiv.org/abs/2110.00145)). Stutz and Zufferey, "Comparing Channel Restrictions of CSMs, HMSCs and MSTs", EXPRESS/SOS 2022, arXiv 2209.10328 ([SZ22](https://arxiv.org/abs/2209.10328)). Padovani and Zavattaro, "Fair Termination of Asynchronous Binary Sessions", ECOOP 2025, arXiv 2503.07273 ([PZ25](https://arxiv.org/abs/2503.07273)).
- For LiM, LiMR and DY13 I read the main text plus the theorem statements. I did **not** read the proofs in the appendices or technical reports.
- **NOT read in full text** (known only through quotations in the papers above):
  - Honda, Yoshida and Carbone, POPL 2008 / JACM 2016. Every copy I tried was refused or missing: `www.doc.ic.ac.uk` (proxy 403), `spiral.imperial.ac.uk` (proxy 403), and mrg.cs.ox.ac.uk (no PDF linked; guessed paths returned 404).
  - Brand and Zafiropulo, JACM 1983. No open copy was attempted beyond search.
  - Cécé and Finkel, Information and Computation 2005. `www.lsv.fr` was refused by the proxy (403) and `www.sciencedirect.com` was refused by the proxy (403).
  - Gouda, Manning and Yu 1984. No open copy was found.
  - Ciccone and Padovani, POPL 2022 ("Fair termination of binary sessions"). The `iris.unito.it` download produced no file.
  - Lange, Tuosto and Yoshida, POPL 2015.
- Statements marked **[Inference]** are my own reasoning and are not claims made by any paper.

## Q1. What are global types, projection (plain / full / generalised merge) and local types? What does projection guarantee? What do the results reduce to with exactly two participants?

### Takeaway
A global type is a choreography of `p→q:{m_i.G_i}` exchanges. Projection keeps one role's actions. For a role that is not involved in a choice, projection *merges* the branches:
- **Plain merge** requires the branches to be identical.
- **Full merge** unions the input branches from the same sender.
- **Generalised merge** also allows inputs from different senders, guarded by a causality / "available messages" analysis.

Projection guarantees trace equivalence between G and its projections under asynchronous FIFO semantics ([DY13] Thm 3.1). In the synchronous π-calculus it guarantees safety, deadlock-freedom and liveness ([LiMR] Thm 3.3 / 4.6). Under the automata-theoretic definition, implementability means protocol fidelity plus deadlock freedom ([MMSZ21] Thm 16, [LSWZ23] Thm 6.1 / 7.1).

With exactly two roles, every exchange involves both roles, so the merge operator is never invoked. Plain, full and generalised projection then coincide, and the full-merge subject-reduction flaw (Q2) cannot arise **[Inference]**.

### Cited Findings
**Syntax and projection (classic):**
- Global type syntax: "G ::= p→q: {m_i(S_i) . G_i}_{i∈I} | µt.G | t | end with p ≠ q, I ≠ ∅" (Def. 3.2). Projection (Def. 3.3) yields "r⊕_{i∈I} m_i(S_i).(G_i↾p) if p = q", "q&_{i∈I} m_i(S_i).(G_i↾p) if p = r", and "⊓_{i∈I} G_i↾p if q ≠ p ≠ r". Here "⊓ is the merge operator for session types, that could be either the plain merging defined as S ⊓ S = S, or the full merging", where full merging unions external choices from the same role `p&…` and requires internal choices to be identical — [LiM §3, Fig. 3](https://mrg.cs.ox.ac.uk/publications/less-is-more-multiparty-session-types-revisited/preprint.pdf)
- Local (session) types: "S,T ::= p&_{i∈I} m_i(S_i).S′_i | p⊕_{i∈I} m_i(S_i).S′_i | end | µt.S with I ≠ ∅, and m_i pairwise distinct" (Def. 2.4). Branching is external choice (receive from p) and selection is internal choice (send to p) — [LiM §2.2](https://mrg.cs.ox.ac.uk/publications/less-is-more-multiparty-session-types-revisited/preprint.pdf)
- LiMR Def. 3.1 uses full merging only. Ex. 3.2 spells out the rules:
  - "Two external choice (branching) types from the same role with disjoint labels can be merged … However, this does not apply to internal choices."
  - "Two external choices from different roles cannot be merged."
  - Same labels with different payloads are unmergeable.
  - `A→B:{greet.C→A:farewell, farewell.C→A:greet}` is not projectable onto C because "C is not involved in the interactions between A and B, C is not aware of which message to send."
  - [LiMR §3.1](https://arxiv.org/abs/2402.16741)
- Plain merging "requires that, in a branching, the projections for uninvolved roles yield identical local types across all branches." It was introduced in [Honda et al. 2008] and [Bettini et al. 2008]. Full merging "was first introduced by Yoshida et al. [99] and further developed", and "is implemented in the Scribble protocol description language" — [LiMR §1](https://arxiv.org/abs/2402.16741)
- DY13 Def. 3.1 uses a "mergeability relation ⋈", defined as "the smallest congruence relation over local types such that ∀i ∈ (K∩J).T_i ⋈ T′_i, ∀k ∈ (K\J), ∀j ∈ (J\K). a_k ≠ a_j ⟹ p?{a_k.T_k} ⋈ p?{a_j.T′_j}". It adds: "We say that G is well-formed if for all p ∈ P, G↾p is defined." — [DY13 §3](https://arxiv.org/abs/1304.1902)

**Generalised merge:**
- MMSZ21's generalised merge "allow[s] a role to learn which branch has been taken through messages received from different senders … When limiting the reception to messages from a single role, one can rely on the FIFO order provided by the corresponding channel. However, messages coming from different sources are only partially ordered. Thus … our merge operator looks at the result of a causality analysis on the global type." It "generalises the full merge by Scalas and Yoshida." — [MMSZ21 §2.2, Def. 7](https://arxiv.org/abs/2107.03984)
- Ex. 5 of the same paper shows that a naive generalisation (always merging external choices from different senders) "can be unsound": in a load-balancing variant, a Client receiving `Worker2?reply` first "is consistent with the choice RL", which yields executions not specified by the global type — [MMSZ21 Ex. 5](https://arxiv.org/abs/2107.03984)

**What projection guarantees:**
- Asynchronous trace equivalence: "Theorem 3.1 (soundness and completeness). Let G be a global type with participants P and let T⃗ = {G↾p}_{p∈P} be the local types projected from G. Then G ≈ (T⃗; ε⃗)." Here ≈ is trace equivalence, and local-type configurations carry unbounded FIFO queues w_pq — [DY13 §3](https://arxiv.org/abs/1304.1902)
- Synchronous, by association: "Theorem 3.3 … If ∆ is associated with G for s: ∆ ⊑_s G, then ∆ is s-safe, s-deadlock-free, and s-live." "Theorem 4.6 (Process Deadlock-Freedom, Liveness). Assume ∅ ⊢ P ▷ {s[p] : G↾p}_{p∈roles(G)}, where P ≡ Π_{p∈roles(G)} P_p … each P_p is either 0 (up to ≡), or only plays p in s … Then, P is deadlock-free and live." — [LiMR §3.6, §4.4](https://arxiv.org/abs/2402.16741)
- Bottom-up view: "Lemma 5.9 (9) assume dom(Γ) = {s}. Then: ∃G : fproj_{G,s}(Γ) ⟹ live⁺(Γ)" (the converse does not hold). Remark 5.16: "global types / projections (Fig.3) are ways to produce live⁺ typing contexts" — [LiM §5.4–5.5](https://mrg.cs.ox.ac.uk/publications/less-is-more-multiparty-session-types-revisited/preprint.pdf)
- Implementability: "Definition 14 (Implementability). A global type G is said to be implementable if there exists a CSM {{A_p}} s.t. (i) [protocol fidelity] L({{A_p}}) = C∼(L(G)), and (ii) [deadlock freedom] {{A_p}} is deadlock free." "Theorem 16. If a global type G is projectable, then G is implementable." — [MMSZ21 §3.2–3.3](https://arxiv.org/abs/2107.03984)
- Completeness and complexity: LSWZ23 present "the first projection operator that is sound, complete, and efficient". It separates synthesis (subset construction) from checking (Send/Receive Validity). "Theorem 7.1 (Completeness). If G is implementable, then {{P(G,p)}} …" implements it; "Theorem 8.1. The MST implementability problem is in PSPACE." — [LSWZ23](https://arxiv.org/abs/2305.17079)
- Syntactic projection is incomplete: in the "odd-even" protocol, role r "can deduce [the branch] from the parity of the number of o messages", and "Syntactic projection operators fail to create such transitions" — [LSWZ23 §2](https://arxiv.org/abs/2305.17079)

**Channel restrictions and the binary special case:**
- "Theorem 3 H8: The execution language C∼(L(G)) is half-duplex, existentially 1-bounded, and 1-synchronisable for any global type G" — [SZ22 §4](https://arxiv.org/abs/2209.10328)
- Binary special case in CFSM terms: "The subclass which fully characterises binary session types was actually proposed by Gouda, Manning and Yu in 1984 … First, the communications are deterministic … Secondly, there is no mixed state (each state has either only sending actions or only receiving actions). Third, these two machines have compatible traces (i.e. dual) … Breaking one of these conditions allows deadlock situations and breaking one of the first two conditions makes the compatibility checking undecidable [15]" — [DY13 §1](https://arxiv.org/abs/1304.1902). This is a quotation of Gouda et al.; I did not read the original.
- "In the two machines case, there exists a sound and complete condition called compatible [15] … Tr(M1) = Φ(Tr(M2)) (i.e. the traces of M1 are exactly the set of dual traces of M2)." Multiparty compatibility is presented as the extension of this to n ≥ 2 — [DY13 §4](https://arxiv.org/abs/1304.1902)
- LiMR: "Our present work supports binary sessions as a special case, without requiring either consistency or medium processes"; "In binary session types, such an invariance property φ is known as balancedness [40], which requires the two endpoints of a channel to carry dual types" — [LiMR §1, §5.1](https://arxiv.org/abs/2402.16741)

### Inferences
- **[Inference]** In Def. 3.3 of LiM and Def. 3.1 of LiMR, the merge operator is only applied in the case "p ≠ q and p ≠ r", that is, for a role not involved in the exchange. With exactly two roles, every exchange involves both roles, so the merge case never fires. Plain, full and generalised merge therefore all give the same projection, and every binary global type that is well-formed in one sense is well-formed in the others. Each projection is the other's exact dual, swapping ⊕ and &.
- **[Inference]** For two roles, consistency (LiM Def. 3.8: S↾q ⩽ T↾p) holds trivially for projections, because the partial projection of a binary local type onto the only other role is the whole type and the two projections are dual. So the counterexample pattern of Q2, which needs a third role that is unaware of a branch, cannot be built with two roles.
- **[Inference]** A library automaton that both peers hold identically, where every transition is labelled `sender→receiver:label`, is a binary global type in graph form. Each peer's "position" is a state of its own projection. DY13's projection-to-CFSM translation (Def. 3.5, Prop. 3.1: the result "is deterministic, directed and has no mixed states") gives the per-peer machines.

### Gaps
- I did not read Honda, Yoshida and Carbone (POPL 2008 / JACM 2016), so I cannot quote their projection definition or linearity conditions directly. LiMR (§5.1) and LiM (§8.1 table) state that it uses plain or stricter projection ("≤ plain").
- I did not read the original definition of binary duality / session types in Honda, Vasconcelos and Kubo 1998. The "balancedness" quote above comes from LiMR.

## Q2. What exactly was wrong with the original MPST results, as shown by "Less is More" (POPL 2019), and what did "Less is More Revisited" change? Corrected statements.

### Takeaway
The premise needs correcting. **Both papers classify Honda, Yoshida and Carbone 2008/2016 as correct.** Those papers use plain projection, which guarantees consistency.

The flaw LiM found is in *later* works that use **full merging**. Their subject-reduction proofs relied on the invariant "projections are consistent", and full merging does not preserve consistency. LiM also argued that classic consistency is over-restrictive: even the 3-role OAuth example is not consistent.

The two papers fix this differently:
- **LiM** replaces consistency with a parametric behavioural *safety* invariant (bottom-up).
- **LiMR** keeps global types and full merging (top-down) and proves subject reduction using an **association** invariant: each entry is a subtype of the projection.

LiMR states that "both the theorem and the projection algorithm under full merging remain correct" and that only the old *proofs* were unsound. LiMR also corrects LiM's definition of process liveness.

### Cited Findings
**LiM's diagnosis:**
- The naive subject reduction statement "Γ ⊢ P and P → P′ implies ∃Γ′ : Γ′ ⊢ P′ … is wrong". Classic MPST therefore use "Γ ⊢ P with Γ consistent and P → P′ implies ∃Γ′ consistent: Γ →* Γ′ and Γ′ ⊢ P′" — [LiM §1, eqs. (3)–(4)](https://mrg.cs.ox.ac.uk/publications/less-is-more-multiparty-session-types-revisited/preprint.pdf)
- Consistency is defined as: "Definition 3.8. Γ is consistent iff, ∀s, p ≠ q, S, T, {s[p]:S, s[q]:T} ⊆ Γ implies S↾q ⩽ T↾p" (partial projections, duality). The OAuth projections are not consistent because "the partial projections S_s↾a and S_a↾s are undefined" — [LiM §3.1](https://mrg.cs.ox.ac.uk/publications/less-is-more-multiparty-session-types-revisited/preprint.pdf)
- The two claims:
  - "(C1) overly restrictive: requiring Γ consistent drastically constrains typability … the restrictive 'plain merging' projection of [Honda et al. 2008, Def. 4.1] and [Coppo et al. 2015a, Def. 1], guarantees consistency by rejecting many correct protocols"
  - "(C2) inflexible and error-prone: if we use a 'full merging' projection as in, e.g., Yoshida et al. [2010] or Deniélou et al. [2012], then Γ might not be consistent. This means that the proofs of subject reduction depending on 'full merging' (e.g. [Yoshida et al. 2010, Thm 3.5], [Deniélou et al. 2012, Thm 4.6], and successive papers discussed in §8) do not work"
  - [LiM §3.1](https://mrg.cs.ox.ac.uk/publications/less-is-more-multiparty-session-types-revisited/preprint.pdf)
- LiM's classification table (§8.1):
  - (a) Bettini et al. 2008; Carbone et al.; Coppo et al. 2015a; **Honda et al. [2008, 2016]**: projection "≤ plain", consistency "yes", subject reduction "correct", claim (C1).
  - (b) Caires and Pérez 2016; Chen 2015; Deniélou et al. 2012; Deniélou and Yoshida 2012; Toninho and Yoshida 2016: projection "≥ full", consistency "no", subject reduction "**flawed**", claim (C2).
  - (c) Scalas et al. 2017a; Toninho and Yoshida 2017: projection "full", consistency "yes (required)", subject reduction "correct".
  - [LiM §8.1](https://mrg.cs.ox.ac.uk/publications/less-is-more-multiparty-session-types-revisited/preprint.pdf)
- Several papers had claimed that projected contexts are consistent: "Several MPST papers claim that if Γ is obtained by projecting a global type G, then Γ is consistent (see e.g.: [Deniélou et al. 2012, p.28], [Coppo et al. 2015a, Prop. 1], [Chen 2015, Prop. 2])" — [LiM §3.1](https://mrg.cs.ox.ac.uk/publications/less-is-more-multiparty-session-types-revisited/preprint.pdf)

**LiM's correction (bottom-up, parametric safety):**
- "Definition 4.1. φ is a safety property of typing contexts iff: [S-⊕&] φ(Γ, s[p]:q⊕_{i∈I} m_i(S_i).S′_i, s[q]:p&_{j∈J} m_j(T_j).T′_j) implies I ⊆ J, and ∀i∈I: S_i ⩽ T_i; [S-µ] φ(Γ, s[p]:µt.S) implies φ(Γ, s[p]:S{µt.S/t}); [S-→] φ(Γ) and Γ → Γ′ implies φ(Γ′)."
- "Theorem 4.6 (Subject Reduction). Assume Θ·Γ ⊢ P and Γ safe. Then, P → P′ implies ∃Γ′ safe such that Γ →* Γ′ and Θ·Γ′ ⊢ P′."
- "Corollary 4.7 (Type safety). If ∅·∅ ⊢ P and P →* P′, then P′ has no error."
- [LiM §4](https://mrg.cs.ox.ac.uk/publications/less-is-more-multiparty-session-types-revisited/preprint.pdf)
- "Remark 5.12. By Lemma 5.9(1,9), our general session type system instantiated with φ = fproj_{G,s} subsumes the classic MPST theory, and also proves subject reduction and type safety in presence of 'full-merging' global type projections … This retroactively fixes some flawed results in literature" — [LiM §5.4](https://mrg.cs.ox.ac.uk/publications/less-is-more-multiparty-session-types-revisited/preprint.pdf)
- Safety alone is weak: the context `s[p]:q&m1.r⊕m2, s[q]:r&m3.p⊕m1, s[r]:p&m2.q⊕m3` "is safe but deadlocked" — [LiM §5](https://mrg.cs.ox.ac.uk/publications/less-is-more-multiparty-session-types-revisited/preprint.pdf)
- "Theorem 5.15. Assume ∅·Γ ⊢ P, with Γ safe, P ≡ Π_{p∈I} P_p, each P_p having guarded definitions and either being 0 (up-to ≡), or only playing role p in s. Then, (1) df(Γ) implies that P is deadlock-free; (2) term(Γ) implies that P is terminating; (3) nterm(Γ) implies that P is never-terminating; (4) live⁺(Γ) implies that P is live; and (5) live⁺⁺(Γ) implies that P is strongly live."
- "Theorem 5.13 (Decidability of φ). φ(Γ) is decidable … for φ ∈ {consistent, fproj, pproj, safe, term, nterm, df, live, live⁺, live⁺⁺}" (synchronous semantics) — [LiM §5.5](https://mrg.cs.ox.ac.uk/publications/less-is-more-multiparty-session-types-revisited/preprint.pdf)
- Type-level liveness does not transfer to processes under subtyping: "it might seem that if Γ is live … then P should be live, too. But this is not the case, due to a subtle interaction between the typing rule [T-Sub] … and the fact that supertyping does not preserve liveness". LiM introduces live⁺ (under fair traversal) for this reason — [LiM §5.5, Ex. 5.14](https://mrg.cs.ox.ac.uk/publications/less-is-more-multiparty-session-types-revisited/preprint.pdf)

**LiMR's position and correction (top-down, association):**
- On what was actually wrong: "the proofs of the Subject Reduction Theorem given in [99, 30, 19, 92] … rely on an invariance property that is valid under projection with plain merging but invalid under full merging. Consequently, although both the theorem and the projection algorithm under full merging remain correct, the existing proofs are unsound in the general setting with full merging" — [LiMR §1](https://arxiv.org/abs/2402.16741)
- LiMR pushes back on how the flaw has been read: it "has been referred to as 'broken proofs' or 'unsound results' … Without careful qualification, such assessments may be over-generalised into conclusions about the soundness of the top-down approach (with mergeability), or even about global types being problematic in general" — [LiMR §1](https://arxiv.org/abs/2402.16741)
- Concrete counterexample: `Gw = A→B:{add(int).B→C:add(int).C→A:forward(int).end, sub(int).B→C:forward(int).end}`. Its full-merge projections "fail to be consistent, since the partial projections T″_A↾C and T″_C↾A are undefined. Intuitively, the interaction between C and A is branch-dependent on B" — [LiMR §1, eqs. (5)–(6)](https://arxiv.org/abs/2402.16741)
- "Definition 3.7 (Association of Global Types and Typing Contexts). A typing context ∆ is associated with a global type G for a multiparty session s, written ∆ ⊑_s G, iff ∆ can be split into two disjoint (possibly empty) sub-contexts ∆ = ∆↾⩽, ∆end where: 1. ∆↾⩽ contains subtypes of projections of G: dom(∆↾⩽) = {s[p] | p ∈ roles(G)}, and ∀p ∈ roles(G): ∆↾⩽(s[p]) ⩽ G↾p; 2. ∆end contains only terminated endpoints" — [LiMR §3.4](https://arxiv.org/abs/2402.16741)
- Operational correspondence:
  - "Theorem 3.1 (Soundness of Association) … ∆ ⊑_s G. If G −α→ G′ where α = s[p][q]m, then there exist m′, α′, ∆′, and G″, such that α′ = s[p][q]m′, G −α′→ G″, ∆′ ⊑_s G″, and ∆ −α′→ ∆′."
  - "Theorem 3.2 (Completeness of Association) … If ∆ −α→ ∆′ where α = s[p][q]m, then there exists G′ such that ∆′ ⊑_s G′ and G −α→ G′."
  - [LiMR §3.4](https://arxiv.org/abs/2402.16741)
- Corrected subject reduction and type safety:
  - "Theorem 4.1 (Subject Reduction via Association). Assume Γ ⊢ P ▷ ∆ where ∀s ∈ ∆ : ∃G_s : ∆_s ⊑_s G_s. If P → P′, then ∃∆′ such that ∆ →* ∆′, Γ ⊢ P′ ▷ ∆′, and ∀s ∈ ∆′ : ∃G′_s : G_s →* G′_s and ∆′_s ⊑_s G′_s."
  - "Theorem 4.2 (Subject Reduction). Assume Γ ⊢ P ▷ ∆, where ∀s ∈ ∆ : ∃G_s : ∆_s = {s[p] : G_s↾p}_{p∈roles(G_s)}. If P → P′, then ∃∆′ such that Γ ⊢ P′ ▷ ∆′, and ∀s ∈ ∆′ : ∃G′_s : G_s →* G′_s and ∆′_s = {s[p] : G′_s↾p}_{p∈roles(G′_s)}."
  - "Corollary 4.3 (Type Safety). Assume ∅ ⊢ P ▷ ∅. If P →* P′, then P′ has no error."
  - [LiMR §4.2](https://arxiv.org/abs/2402.16741)
- Property hierarchy: "Theorem 3.4 … (4) ∃G : ∆ ⊑_s G ⟹ safe(s,∆) [converse fails]; (5) … ⟹ df(s,∆); (6) … ⟹ live(s,∆)". "Example 3.10 … ∆_F … is s-safe, s-deadlock-free, and s-live, but not associated with any global type" — [LiMR §3.7](https://arxiv.org/abs/2402.16741)
- Correction of LiM's process liveness: "Remark 4.1 (Correction of Process Liveness in Scalas and Yoshida [84]) … the witness context C′ is unrestricted … For example, consider the process P = s[p][q]⊕m⟨5⟩.0, which is not live … one may take C′ = [ ] | P to obtain P →* 0 | P = C′[0], making the liveness notion hold vacuously … Def. 4.2 addresses this issue by requiring C ⇝* C′ … the process liveness property adopted in existing work (e.g. [65, 3, 7]) relies on the definition in [84], and may therefore require corresponding revision" — [LiMR §4.4](https://arxiv.org/abs/2402.16741)
- LiMR's updated classification table:
  - (a) [52, 53, 5, 14, 13, 25] (52/53 = Honda et al. 2008/2016): "≤ plain", consistency yes, association no, "correct".
  - (b) [99, 31, 30, 19, 92]: "≥ full", no, no, "flawed".
  - (c) [82, 93]: full, consistency required, correct.
  - (d) [1, 2, 101, 54]: full, association, correct.
  - (e) [33, 43, 10, 65]: full, neither, correct.
  - [LiMR §5.1](https://arxiv.org/abs/2402.16741)
- **Scope caveat:** LiMR is synchronous: "Scalas and Yoshida [84] extend their theory to asynchronous MPST and establish a corresponding subject reduction result ([84, §7]), whereas this work focuses on the synchronous setting." Its association "is formulated for a synchronous model", whereas Barwell et al. [1, 2] and Hou et al. [54] "assume asynchronous communication" — [LiMR §1, §5.1](https://arxiv.org/abs/2402.16741)

**Other corrections found in the same literature:**
- MMSZ21 Fig. 3 shows that "previous results for the asynchronous setting are flawed":
  - Barbanera et al.'s choreography-automata conditions are sound synchronously but "when lifting them to the asynchronous setting, they miss the subtle introduction of partial order for messages from different senders".
  - Hélouët and Jard's reconstructibility: "This counterexample contradicts their result [33, Thm. 15]".
  - MMSZ21 itself thanks Barbanera, Lanese and Tuosto "for pointing out that an earlier version of the counterexample in Figure 3a was over-simplified".
  - [MMSZ21 §5 and Acknowledgements](https://arxiv.org/abs/2107.03984)
- LSWZ23 erratum: "A previous version of this paper claimed that the implementability problem for MSTs is PSPACE-hard, but there was an error in the proof. This version has since been edited to remove the claim" — [LSWZ23 §1 footnote](https://arxiv.org/abs/2305.17079)

### Inferences
- **[Inference]** For a library with exactly two peers, the LiM/LiMR flaw is irrelevant. The flaw needs full merging, which is only invoked for third parties (see Q1). Projections of binary protocols are consistent, so both the classic consistency-based proof and the newer proofs cover them.
- **[Inference]** The more relevant lesson for a library is the LiM/LiMR distinction between safety, deadlock-freedom and liveness (they are strictly separate properties), together with LiMR's caution that liveness definitions are easy to get subtly wrong (Remark 4.1).

### Gaps
- I could not read HYC 2008/2016 to check independently whether they contain any flaw. The claim that they are correct rests on LiM §8.1 and LiMR §5.1.
- I could not read the technical report [Scalas and Yoshida 2018a] or the LiMR appendix proofs.
- LiMR v6 (May 2026) differs from earlier versions: it is a journal-style extension of the ECOOP 2024 "Yoshida and Hou [101]" paper. I quoted v6 only.

## Q3. Communicating finite-state machines (Brand and Zafiropulo 1983), multiparty compatibility (Deniélou and Yoshida 2013), half-duplex systems (Cécé and Finkel 2005), and bottom-up vs top-down checking

### Takeaway
CFSMs are finite automata whose transitions are `pq!a` and `pq?a`, communicating over unbounded FIFO channels, one per ordered pair. General CFSMs are Turing-powerful, so deadlock, orphan messages and unspecified receptions are undecidable.

Two decidable islands matter here:
- **Basic machines plus multiparty compatibility** ([DY13]). Basic means deterministic, directed, and no mixed states; multiparty compatibility is checked on 1-bounded executions. These systems are safe and correspond exactly to projectable global types. k-MC ([LY19]) widens this to asynchronous patterns.
- **Binary half-duplex systems** (Cécé and Finkel, known to me only via [DLL21] and [SZ22]). Here at most one of the two directions holds messages, the reachable set is regular, and verification is polynomial.

Top-down checking (project a global type) is decidable even under asynchrony. Bottom-up checking (verify a set of local types directly) is more expressive, but under asynchrony it is undecidable in general and needs approximations.

### Cited Findings
**CFSMs and communicating systems:**
- "Definition 2.1 (CFSM). A communicating finite state machine is a finite transition system given by a 5-tuple M = (Q, C, q0, A, δ) where (1) Q is a finite set of states; (2) C = {pq ∈ P² | p ≠ q} is a set of channels; (3) q0 ∈ Q is an initial state; (4) A is a finite alphabet of messages, and (5) δ ⊆ Q×(C×{!,?}×A)×Q is a finite set of transitions" — [DY13 §2](https://arxiv.org/abs/1304.1902)
- State kinds: "A state q ∈ Q whose outgoing transitions are all labelled with sending (resp. receiving) actions is called a sending (resp. receiving) state. A state q ∈ Q which does not have any outgoing transition is called final. If q has both sending and receiving outgoing transitions, q is called mixed. We say q is directed if it contains only sending (resp. receiving) actions to (resp. from) the same participant." Deterministic means "(q, ℓ, q′), (q, ℓ, q″) ∈ δ imply q′ = q″" — [DY13 §2](https://arxiv.org/abs/1304.1902)
- "Definition 2.4 (safety and liveness). (1) A communicating system S is deadlock-free (resp. orphan message-free, reception error-free) if for all s ∈ RS(S), s is not a deadlock (resp. orphan message, unspecified reception) configuration. (2) S satisfies the liveness property if for all s ∈ RS(S), there exists s →* s′ such that s′ is final." These configuration properties are:
  - Deadlock: "s is not final, and w⃗ = ε⃗ and each q_p is a receiving state".
  - Orphan message: "all q_p ∈ q⃗ are final but w⃗ ≠ ∅".
  - Unspecified reception: "q_q is a receiving state and (q_q, pq?a, q′_q) ∈ δ implies that |w_pq| > 0 and w_pq ∉ aA*".
  - "They are undecidable in general CFSMs."
  - [DY13 §2](https://arxiv.org/abs/1304.1902)
- Asynchronous typing contexts are CFSMs: "the pairing of a session type with a message queue … corresponds to a Communicating Finite-State Machine (CFSM) [Brand and Zafiropulo 1983], and makes typing contexts Turing-powerful [Bartoletti et al. 2016, Thm. 2.5]" — [LiM §7](https://mrg.cs.ox.ac.uk/publications/less-is-more-multiparty-session-types-revisited/preprint.pdf)

**Multiparty compatibility (DY13):**
- Local types translate to basic CFSMs: "Proposition 3.1 (local types to CFSMs). Assume T_p is a local type. Then A(T_p) is deterministic, directed and has no mixed states. We say that a CFSM is basic if it is deterministic, directed and has no mixed states. Any basic CFSM can be translated into a local type." "Proposition 3.2 … If a CFSM M is basic, then M ≈ T(M). If T is a local type, then T ≈ A(T)" — [DY13 §3](https://arxiv.org/abs/1304.1902)
- Why a stronger property is needed: "basic CFSMs correspond to the natural generalisation of half-duplex systems [8, §4.1.1] … In this class, the safety properties of Definition 2.4 are however undecidable [8, Theorem 36]. We therefore need a stronger (and decidable) property" — [DY13 §4](https://arxiv.org/abs/1304.1902)
- "Definition 4.2 (multiparty compatible system). A system S = (M1,..,Mn) (n ≥ 2) is multiparty compatible if for any 1-bounded reachable stable state s ∈ RS1(S), for any sequence of actions ℓ1···ℓk from s in M_i, there is a sequence of transitions ϕ1·t1·ϕ2·t2·ϕ3···ϕk·tk from s in a CFSM corresponding to S_{−i} … where ϕ_j is either empty or an alternation, ℓ_j = Φ(act(t_j)) and i ∉ act(ϕ_j)" — [DY13 §4](https://arxiv.org/abs/1304.1902)
- Main results:
  - "Theorem 4.1. Assume S = (M_p)_{p∈P} is basic and multiparty compatible. Then S satisfies the three safety properties in Definition 2.4. Further, if there exists at least one M_q which includes a final state, then S satisfies the liveness property."
  - "Proposition 4.1. If all the CFSMs M_p are basic, there is an algorithm to check whether (M_p) is multiparty compatible."
  - "Theorem 4.2 (synthesis). Suppose S is a basic system and multiparty compatible. Then there is an algorithm which successfully builds well-formed G such that S ≈ G if such G exists, and otherwise terminates."
  - "Theorem 4.3 (soundness and completeness in CMSA). Suppose S is basic and multiparty compatible. Then there exists G such that S ≈ G. Conversely, if G is well-formed, then there exists S which satisfies the three safety properties in Definition 2.4 and S ≈ G."
  - [DY13 §4](https://arxiv.org/abs/1304.1902)
- Proof strategy for Theorem 4.1: "any basic S which satisfies multiparty compatible is stable … any trace can be translated into a 1-bounded execution after some appropriate executions … Liveness is a consequence of the orphan message- and deadlock-freedom" (proof sketch; full proof in Appendix B, not read) — [DY13 §4](https://arxiv.org/abs/1304.1902)

**k-multiparty compatibility (LY19):**
- LY19 generalise to asynchrony. Synchronous MC rejects safe fire-and-forget patterns: "the system cannot be executed synchronously … hence it is rejected by all definitions of smc from previous works, even though the system is safe" — [LY19 §1](https://arxiv.org/abs/1901.09606)
- Their safety notion is "Definition 4 (k-Safety) … (er) ∀pq ∈ C, if w_pq = a·w′, then (q⃗; w⃗) →*_k pq?a→_k. (pg) ∀p ∈ P, if q_p is receiving, then (q⃗; w⃗) →*_k qp?a→_k for q ∈ P and a ∈ Σ." "Definition 9 (k-Multiparty compatibility). S is k-multiparty compatible (k-mc) if it is k-safe and k-exhaustive." "Theorem 1. If S is k-obi, ibi, and k-mc, then it is safe." "Remark 4. It is undecidable whether there exists a bound k for which an arbitrary system is k-mc." Checking k-mc for a given k is PSPACE-complete (Theorem 2) — [LY19 §2–3](https://arxiv.org/abs/1901.09606)
- Directedness gives the bound-independence premises: "Proposition 1. (1) If S is send directed, then S is k-obi for all k. (2) If S is receive directed, then S is ibi." Remark 3 adds that projections of Scribble global types "validate 1-obi by construction since they are projections of synchronous specifications where choices must be located at a unique sender" — [LY19 §2](https://arxiv.org/abs/1901.09606)

**Half-duplex (Cécé and Finkel 2005, via secondary sources):**
- "Binary half-duplex systems … are binary systems such that all reachable configurations (l1, l2, b1, b2) are such that either b1 = ε or b2 = ε" — [DLL21 §5](https://arxiv.org/abs/2110.00145)
- "In [5], Cece and Finkel show that (1) whether a system is half-duplex is decidable in polynomial time, (2) the set of reachable configurations is regular, and (3) properties like progress and boundedness are decidable in polynomial time" — [DLL21 §1](https://arxiv.org/abs/2110.00145)
- "Cece and Finkel showed that, for a binary half-duplex system S, RS(S) is regular and computable in polynomial time [5, Theorem 26]" — [DLL21 §4](https://arxiv.org/abs/2110.00145)
- "Half-duplex CSMs with more than two processes are Turing-powerful [17, Thm. 38]"; "model checking PLTL or CTL is still undecidable" even for two processes — [SZ22 §3.2](https://arxiv.org/abs/2209.10328)
- "for a given a binary system S without orphan messages, the following two are equivalent: (1) S is binary half-duplex, and (2) S is greedy"; the motivation given is "half-duplex communications are considered a good practice to avoid send-send deadlocks. Language support for enforcing this discipline of communication includes, for instance, binary session types" — [DLL21 §1, §5](https://arxiv.org/abs/2110.00145)

**Bottom-up vs top-down:**
- LiM bottom-up, asynchronous: "Asynchrony makes φ (and type checking) undecidable"; LiM gives decidable approximations:
  - "(M1) consistency is decidable, and implies asynchronous safety".
  - "(M2) … if Γ is synchronously live … then Γ is also asynchronously live … this means that any Γ projected from a global type is asynchronously live⁺".
  - "(M3) given n ≥ 1, we can decide if Γ enqueues at most n messages; if so, Γ is finite-state, hence async safety/liveness are decidable."
  - [LiM §1, §7](https://mrg.cs.ox.ac.uk/publications/less-is-more-multiparty-session-types-revisited/preprint.pdf)
- LiMR on the trade-off: "the bottom-up offers greater typability but incurs higher computational cost … in asynchronous MPST … type checking becomes undecidable under the bottom-up approach, whereas decidability is preserved by the top-down procedure" (with a footnote that this excludes subtyping: "asynchronous subtyping checking is generally undecidable") — [LiMR §1](https://arxiv.org/abs/2402.16741)
- LiM: some valid protocols have no global type: "the recursive two-buyers protocol (2) … cannot be projected from any global type" — [LiM §3.2](https://mrg.cs.ox.ac.uk/publications/less-is-more-multiparty-session-types-revisited/preprint.pdf)

### Inferences
- **[Inference]** For two peers on one bidirectional ordered byte stream (two FIFO directions), the relevant model is a *binary* CFSM system with two channels. This is exactly the class where both Gouda–Manning–Yu (via DY13) and Cécé–Finkel (via DLL21/SZ22) give strong decidability. The library's setting is therefore in the best-understood corner of the theory.
- **[Inference]** A library that holds one shared automaton and derives each peer's machine from it is doing top-down checking with an implicit global type. A check performed on the shared automaton (single-threaded, synchronous view) then transfers to the asynchronous execution by DY13 Thm 3.1/4.3 and LiM (M2), provided the shared automaton is a well-formed binary global type (see Q4).

### Gaps
- I did not read Brand and Zafiropulo 1983 or Cécé and Finkel 2005 themselves. Their definitions and theorem numbers are known to me only through DY13, LiM, DLL21 and SZ22. Hosts that refused the connection: `www.lsv.fr` and `www.sciencedirect.com`.
- I did not read Lange, Tuosto and Yoshida (POPL 2015) on generalised multiparty compatibility (GMC) with mixed states. It is only mentioned in LY19 §6.

## Q4. When is it safe for two asynchronous peers' positions in a shared automaton to differ while messages are in flight? Is there a theorem for "each state has one sender and receives are deterministic on labels"? What about mixed states?

### Takeaway
Yes, there are theorems, not just inferences, for this exact class.

With two peers, "each state has one sender" makes each peer's projected machine free of mixed states and (trivially) directed. "Receives deterministic on labels" makes it deterministic. Together these make the machines *basic* (DY13).

The theorems:
- **DY13 Thm 4.1 / 4.3**: a basic, multiparty-compatible system has no deadlock, no orphan messages and no unspecified receptions under unbounded asynchronous FIFO channels. It is also live in DY13's sense (a final configuration is reachable from every reachable one) if some machine has a final state.
- **DY13 Thm 3.1**: the projections of a well-formed G are trace-equivalent to G under asynchrony.
- For n = 2, multiparty compatibility is Gouda–Manning–Yu "compatibility" (dual traces). Dual projections of one binary global type satisfy it by construction **[Inference]**.
- **SZ22 Thm 3**: any global type's executions are half-duplex. With two peers, in-flight messages only ever travel in one direction at a time, so the "lag" is always the receiver being behind the sender.

Mixed states break this:
- GMY (via DY13): breaking no-mixed-states "allows deadlock situations" and makes compatibility checking undecidable.
- LSWZ23 prove mixed states are never *needed* for implementable global types.
- The theories that do allow simultaneous send and receive (LiM (M3) bounded-queue checking; PZ25 asynchronous subtyping with a diamond property) need extra semantic checks.

### Cited Findings
- The exact class is "basic": "We say that a CFSM is basic if it is deterministic, directed and has no mixed states" (Prop. 3.1). Determinism here is on full actions, including the label: "'Deterministic' often means the same channel should carry a unique value … Here we follow a different definition [8] in order to represent branching type constructs" — [DY13 §2–3](https://arxiv.org/abs/1304.1902)
- "Theorem 4.1. Assume S = (M_p)_{p∈P} is basic and multiparty compatible. Then S satisfies the three safety properties in Definition 2.4 [deadlock-freedom, orphan-message-freedom, reception-error-freedom]. Further, if there exists at least one M_q which includes a final state, then S satisfies the liveness property." The semantics are asynchronous: "(1-b) puts the content a to a channel pq, while (2-b) gets the content a from a channel pq" with unbounded words w_pq ∈ A* — [DY13 §2, §4](https://arxiv.org/abs/1304.1902)
- "Theorem 4.3 … Conversely, if G is well-formed, then there exists S which satisfies the three safety properties in Definition 2.4 and S ≈ G" — [DY13 §4](https://arxiv.org/abs/1304.1902)
- "Theorem 3.1 … Then G ≈ (T⃗; ε⃗)": the asynchronous projected configuration has exactly the traces of G. Footnote 4 says "processes typed by global type G by the typing system in [3, 17] follow the LTS of G". The global-type LTS explicitly represents in-flight messages: "we introduce in the grammar of G the construct p ⇝ p′ : a_j.G_j to represent the fact that the message a_j has been sent but not yet received" — [DY13 §3](https://arxiv.org/abs/1304.1902)
- Binary case (quoting GMY 1984): the three conditions are "deterministic", "no mixed state", and "compatible traces (i.e. dual)"; "Breaking one of these conditions allows deadlock situations and breaking one of the first two conditions makes the compatibility checking undecidable [15]." And: "In the two machines case, there exists a sound and complete condition called compatible [15]" — [DY13 §1, §4](https://arxiv.org/abs/1304.1902)
- Half-duplex and 1-bounded: "Theorem 3 H8: The execution language C∼(L(G)) is half-duplex, existentially 1-bounded, and 1-synchronisable for any global type G". Half-duplex "intuitively requires that, for any two processes P and Q, the channel from P to Q is empty before Q sends a message to P" — [SZ22 §3.1, §4](https://arxiv.org/abs/2209.10328)
- Which messages can be outstanding: LY19 notes that systems of "(send and receive) directed automata are trivially k-ibi and k-obi for all k". "If S is k-ibi, then any automaton that reaches a receiving state is able to fire at most one transition, i.e., receiving states model external choices where the behaviour of the receiving automaton is controlled exclusively by its environment" — [LY19 §2](https://arxiv.org/abs/1901.09606)
- Mixed states are not needed: "Remark 7.2 (Mixed Choice is Not Needed to Implement Global Types) … Send Validity precludes states with both send and receive outgoing transitions. Together, this implies that an implementable global type can always be implemented without mixed choice … `p → q : l. q → r : m. 0 + p → q : r. r → q : m. 0`. Our completeness result thus implies that this type is not implementable. Most MST frameworks implicitly force no mixed choice through syntactic restrictions on local types." "Corollary 5.5 (No Mixed Choice). If P(G,p) satisfies Send Validity, then for all s −x1→ s1, s −x2→ s2 ∈ δ_p, x1 ∈ Σ! iff x2 ∈ Σ!" — [LSWZ23 §5, §7](https://arxiv.org/abs/2305.17079)
- LY19 results are restricted to no mixed states: "we consider only deterministic communicating automata without mixed states, and call them Communicating Session Automata (csa)"; "Because our results apply to automata without mixed states, k-mc is not a strict extension of gmc"; "We believe that it is possible to support mixed states … as long as their outgoing transitions are independent (i.e., if they commute)" (future work) — [LY19 Remark 1, §6–7](https://arxiv.org/abs/1901.09606)
- Crossing sends that are safe asynchronously but outside the global-type class: "take Γ = s[p]:q⊕m1.q&m2, s[q]:p⊕m2.p&m1: it is deadlocked under synchronous semantics, and not projectable from any global type — but under asynchrony, the top-level outputs of p and q can be both enqueued, and then received; hence, we can decide that Γ enqueues at most 2 messages, and is asynchronously live" — [LiM §7 (M3)](https://mrg.cs.ox.ac.uk/publications/less-is-more-multiparty-session-types-revisited/preprint.pdf)
- An asynchronous binary theory with simultaneous input and output: "we have seen examples of session types that simultaneously enable both input and output transitions. When this happens, such transitions are independent and do not interfere with each other … Proposition 7. If S −?σ→ S′ and S −!τ→ S″, then S′ −!τ→ T and S″ −?σ→ T for some T."
  - Their correctness notion needs a progress side condition: "Definition 8 … 1. either pos(S) or pos(T); 2. if S −!σ→ S′ … then T −?σ→ T′ and (S′, T′) ∈ R; …". The authors explain: "In general this is not enough to guarantee progress because early outputs are only allowed but not mandatory. For example, the types &{a : ⊕{b : 1}} and &{b : ⊕{a : ⊥}} satisfy Items 2 and 3, but two processes strictly adhering to these protocols … would starve. Item 1 requires that at least one of the two types is positive."
  - [PZ25 §3.3–4](https://arxiv.org/abs/2503.07273)
- Asynchronous subtyping (anticipating outputs) is generally undecidable: "asynchronous subtyping checking is generally undecidable (e.g. [44])" — [LiMR §1 footnote 1](https://arxiv.org/abs/2402.16741)

### Inferences
- **[Inference] Precise sufficient conditions for the library's design**, combining DY13 Thm 3.1, 4.1 and 4.3 with SZ22 Thm 3:
  1. One FIFO channel per direction. This holds for one reliable, ordered, bidirectional byte stream, provided message framing preserves order.
  2. The shared automaton is a binary global type in graph form: every non-final state has exactly one designated sender, and every transition is `sender→receiver:label`.
  3. Labels leaving a state are pairwise distinct, so each peer's projection is deterministic.
  4. Each peer's machine is the projection: sends at its own sending states, receives at the other's.

  Under these conditions the projections are basic and dual, hence compatible in the GMY/DY13 sense. The two-peer system then has no deadlocks, no unspecified receptions and no orphan messages, and its traces equal the global automaton's traces even though the peers' positions differ. By half-duplex, at any moment all in-flight messages travel one way, and the receiver's position is a prefix of the sender's path. These conditions are exactly "each state has one sender and receives are deterministic on labels", so this is theorem-backed. The caveat is that DY13's global types are µ-terms rather than arbitrary graphs; DY13 Appendix C extends the result to "generalised multiparty session types … with graph-like control flow", which I did not read.
- **[Inference] What can go wrong with a mixed state** in a shared automaton (a state where both peers may send):
  - Both peers can fire different sends concurrently. Each moves to a successor chosen without seeing the other's message, so the two positions diverge onto different branches.
  - Each then receives a message its new state may not expect. That is an unspecified reception, or a deadlock if both now wait.
  - This is the GMY "breaking … allows deadlock situations" case. It is safe only if the two sends commute back to a common state, as in PZ25 Prop. 7 or LiM's (M3) crossing-sends example.
  - Enforcing "one sender per state" rules this out syntactically, and LSWZ23 Remark 7.2 shows nothing implementable is lost.
- **[Inference]** If a protocol needs "either side may start", the standard top-down encoding is an explicit token or turn message that makes one side the sender. Otherwise a tie-break rule must be shown to produce a commuting diamond.

### Gaps
- I did not read Gouda, Manning and Yu 1984, so I cannot quote its theorem number or check whether its result also bounds the channels. DY13 states it only informally.
- I found no theorem in the full texts I read that specifically treats one *byte* stream carrying framed messages. All results assume message-granular FIFO channels. Treating a framed byte stream as such a channel is an assumption.
- DY13 Theorem 4.1's liveness clause ("if there exists at least one M_q which includes a final state") is quoted verbatim. I did not verify its proof (Appendix B).

## Q5. Which established property corresponds to "an end is reachable from every state", and how is it checked?

### Takeaway
"From every reachable state an end is reachable" appears under several names, each with a precise definition:
- **Liveness** in the CFSM sense: [DY13] Def. 2.4(2), "for all s ∈ RS(S), there exists s →* s′ such that s′ is final".
- **Weak termination of every reachable state**, which by [PZ25] Thm 4 is equivalent to **fair termination** (termination under full fairness).
- **Fairly terminating session types** ([PZ25] Def. 25).

It is *not* "deadlock-freedom", which permits infinite loops with no exit, nor "termination", which requires every run to end. LiM and LiMR's "liveness" is a different property: every pending action eventually fires under fairness.

On a finite shared automaton the property is a simple graph check: co-reachability of final states from all reachable states **[Inference]**. DY13 Thm 4.1 lifts it to the asynchronous two-peer system for basic, compatible machines with a final state.

### Cited Findings
- CFSM liveness: "(2) S satisfies the liveness property if for all s ∈ RS(S), there exists s →* s′ such that s′ is final", where "A final configuration of the system is s_f = (q⃗; ε⃗) with all q_p ∈ q⃗ final". Note that this requires empty buffers. "Theorem 4.1 … if there exists at least one M_q which includes a final state, then S satisfies the liveness property" — [DY13 §2, §4](https://arxiv.org/abs/1304.1902)
- Weak and fair termination:
  - "We say that P is weakly terminating if it has a finite run, that P is terminating if every run of P is finite, and that P is diverging if every run of P is infinite."
  - "Definition 2. A run is fair if it contains finitely many weakly terminating processes."
  - "Definition 3. We say that P is fairly terminating if every fair run of P is finite."
  - "Theorem 4. P is fairly terminating iff each Q such that P →* Q is weakly terminating."
  - "an unfair run describes a computation along which termination is always reachable, but it is never reached as if the process is avoiding it on purpose."
  - Deadlock freedom must accompany it: "it really is the combination of deadlock freedom (Definition 1) and some termination property that we wish to enforce".
  - [PZ25 §2](https://arxiv.org/abs/2503.07273)
- At the type level: "Fairly terminating session types are those describing protocols that can always eventually terminate." "Definition 25. We say that S is fairly terminating if, for every maximal strongly fair sequence S = S0 ↦α1 S1 ↦α2 S2 ··· starting from S, there exists k such that S_k ∈ {1, ⊥}." Also: "fairly terminating session types are the only inhabited types in our type system" — [PZ25 §5](https://arxiv.org/abs/2503.07273)
- Why it matters: "the proof of any non-trivial liveness property that concerns the eventual production or consumption of a message on a certain session may require the assumption that every other session eventually terminates. For this reason, ensuring the eventual termination of sessions should be a primary goal of any session type system aimed at enforcing liveness properties"; "Fair termination entails starvation freedom and orphan message freedom" — [PZ25 Abstract, §1](https://arxiv.org/abs/2503.07273)
- LiM's related but distinct properties:
  - "Γ is deadlock-free iff it stops reducing only when it only contains ends".
  - "Γ is terminating iff it always reaches a final configuration, in a finite number of steps".
  - "Γ is never-terminating iff it never stops reducing".
  - Several example protocols are "neither terminating, nor never-terminating: i.e., they might loop forever, but depending on the choices of one or more roles, they can reach a terminated state".
  - These properties are encoded in the modal µ-calculus and model-checked with mCRL2 (Fig. 5, §6), and are decidable for synchronous contexts (Thm 5.13).
  - [LiM §5.3, Ex. 5.10, §6](https://mrg.cs.ox.ac.uk/publications/less-is-more-multiparty-session-types-revisited/preprint.pdf)
- LiMR's liveness is fairness-based and is about pending actions, not ends: "Definition 3.11 (Live Typing Contexts) … ∆ is s-live … iff all paths starting with ∆ that are fair for session s are also live for s", where a live path fires every pending ⊕/& eventually — [LiMR §3.6](https://arxiv.org/abs/2402.16741)
- Stable property, the analogous condition for empty buffers: "S has the stable property (sp) if ∀s ∈ RS(S) : ∃(q⃗; ε⃗) ∈ RS(S) : s →* (q⃗; ε⃗)" — [LY19 Def. 5](https://arxiv.org/abs/1901.09606). LSWZ23: "Any implementation of a global type has the stable property" — [LSWZ23 §10](https://arxiv.org/abs/2305.17079)
- Decidability for always-terminable global types: "Stutz [36] showed that implementability of global types that are always able to terminate is decidable"; and "A global type is terminating [33] iff it does not contain recursion and never-terminating [33] iff it does not contain term 0" — [LSWZ23 §10–11](https://arxiv.org/abs/2305.17079)
- In binary half-duplex systems, "progress" (every reachable configuration is final or can move) is a regular property checkable in polynomial time: "the set NP(S) of configurations that do not satisfy progress is regular and polynomial time computable" — [DLL21 §4.2](https://arxiv.org/abs/2110.00145)

### Inferences
- **[Inference]** The library's acceptance rule ("an end can be reached from every state of the protocol automaton") is the global-type-level counterpart of DY13 liveness and PZ25 weak/fair termination. It is checked by computing the set of states that can reach a final state (backward BFS from final states, linear in states plus transitions) and requiring every reachable state to be in it.
- **[Inference]** Combined with Q4's conditions (basic, dual projections), DY13 Thm 4.1 lifts this to the asynchronous two-peer system: from every reachable configuration, including ones with messages in flight, a final configuration with empty buffers is reachable.
- **[Inference]** The rule does *not* guarantee that the session ever ends. A loop such as `A→B:more` that is always chosen is allowed. Termination then holds only under a fairness assumption on choices (PZ25 Def. 2–3). To guarantee actual termination, the automaton must be acyclic (LSWZ23: "terminating iff it does not contain recursion"), or the implementation must bound loops.
- **[Inference]** Because every message in a binary global type is between the two peers, "end reachable from every state" also implies LiMR-style liveness for the shared automaton under fairness. A pending send or receive at a state lies on some path, and the end is reachable. I have not verified this formally.

### Gaps
- I did not read Ciccone and Padovani, "Fair termination of binary sessions" (POPL 2022, synchronous); PZ25 cites it as [14, 16, 13]. The `iris.unito.it` copy did not download.
- None of the full texts I read names the exact shared-automaton co-reachability check as a theorem. The link between the graph check and DY13 / PZ25 is my inference.
