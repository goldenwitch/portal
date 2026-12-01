# Session type implementations: Rust, async, toolchains, and lessons

Network caveat: in this session only crates.io, github.com (HTML pages, not the API) and web search were reachable. arxiv.org, drops.dagstuhl.de, eptcs, docs.rs, mrg.doc.ic.ac.uk, cs.cmu.edu and groups.inf.ed.ac.uk all failed DNS. So the paper texts could not be read directly. Most paper-level claims below come from abstracts and publisher or group summaries returned by search. Points marked "UNVERIFIED (background knowledge)" come from the researcher's prior knowledge and were not confirmed this session. The report writer should treat them as leads to check, not as facts.

## Rust implementations: protocol syntax, linearity/affinity, async, cancellation/panics, performance, limitations

### Takeaway
Rust session-type libraries fall into three generations:
- First, synchronous binary libraries: `session-types` (2015) and `sesh` (2019).
- Second, multiparty libraries: `mpstthree`/MultiCrusty and Rumpsteak (async). Both add affinity and cancellation, or async reordering checked by external tools such as KMC.
- Third, judgmental and async embeddings: Ferrite and Dialectic.

Every library meets the same wall. Rust is affine, not linear, so a library can rule out wrong operations but cannot force a protocol to finish. The mature answer is to treat a dropped endpoint as cancellation that reaches the peers, rather than to pretend linearity holds. Almost none of these crates is maintained as of 2026: most have had no release since 2019–2022.

### Cited Findings

**Maintenance snapshot (crates.io API, checked 2026-12-01)**

| Crate | Latest version | Last updated | Downloads |
|---|---|---|---|
| `session_types` / `session-types` | 0.3.1 | 2019-03-30 | about 12.3k |
| `sesh` | 0.1.1 | 2021-02-17 | about 3.5k |
| `mpstthree` | 0.1.17 | 2024-04-27 | about 25.7k |
| `rumpsteak` | 0.1.0 | 2021-02-15 | about 1.7k |
| `ferrite-session` | 0.3.0 | 2022-02-23 (repo listed as github.com/maybevoid/ferrite) | about 10.7k |
| `dialectic` | 0.4.1 | 2021-04-01 | about 14.2k |
| `par` | 0.3.10 | 2025-07-23 | about 15k |

Sources: crates.io API: [session-types](https://crates.io/crates/session-types), [sesh](https://crates.io/crates/sesh), [mpstthree](https://crates.io/crates/mpstthree), [rumpsteak](https://crates.io/crates/rumpsteak), [ferrite-session](https://crates.io/crates/ferrite-session), [dialectic](https://crates.io/crates/dialectic), [par](https://crates.io/crates/par).

`par` is the only one of these with a release in 2025. It was not researched further.

**session-types (Jespersen, Munksgaard, Larsen, "Session Types for Rust", WGP 2015)**
- Protocols are written as types: `Send`, `Recv`, `Choose`, `Offer`, `Rec`, `Var`, and `Eps` for the end. A channel has the type `Chan<E, P>`, where `E` is a recursion environment. The `HasDual` trait derives the dual, so the client type is `<Server as HasDual>::Dual`. — [GitHub Munksgaard/session-types README](https://github.com/Munksgaard/session-types)
- Linearity comes from move semantics. Each operation consumes the channel and returns it in the next protocol state. — [README](https://github.com/Munksgaard/session-types)
- Recursion uses a stack of protocols indexed by Peano numbers, which amounts to de Bruijn indices. `enter()` pushes, `Var<Z>`/`zero()` refers to the top of the stack, and `Var<S<N>>`/`succ()` pops. — [README](https://github.com/Munksgaard/session-types)
- The README does not mention async. A secondary survey describes the crate as "only binary sessions, no async". — [README](https://github.com/Munksgaard/session-types); [zylos.ai survey (secondary, 2026)](https://zylos.ai/research/2026-03-15-session-types-behavioral-types-safe-agent-communication/)

**sesh / Rusty Variation (Wen Kokke, ICE 2019, EPTCS; arXiv 1909.05970)**
- It implements Exceptional GV (EGV) in Rust. Programs are "guaranteed to respect a specified protocol" and to be "free from deadlocks and races". — [arXiv 1909.05970](https://arxiv.org/abs/1909.05970) (abstract via search); [ResearchGate](https://www.researchgate.net/publication/335776842_Rusty_Variation_Deadlock-free_Sessions_with_Failure_in_Rust)
- Rust has no exceptions, so errors are returned as values (`Result`). Following EGV, sessions can be cancelled. The paper contrasts this with Jespersen et al. on what happens when a server accidentally drops its endpoint. — [arXiv 1909.05970](https://arxiv.org/abs/1909.05970)
- API: protocols are types such as `Recv<i64, Send<i64, End>>`. Choice is an enum used with `offer!` and `choose!`. Duals come from `<CalcSrv as Session>::Dual`, and `fork(server)` spawns the server side. — [GitHub wenkokke/sesh](https://github.com/wenkokke/sesh)
- The README does not cover async or panic handling. — [GitHub wenkokke/sesh](https://github.com/wenkokke/sesh)

**mpstthree / MultiCrusty (Lagaillardie, Neykova, Yoshida; COORDINATION 2020 and ECOOP 2022 "Stay Safe under Panic")**
- Protocols are built in layers:
  - binary session types for each pair of roles (`Send`, `Recv`, `End`);
  - a "stack" type that orders each role's operations;
  - `MeshedChannels`, which bundle the binary channels, the stack and the role name;
  - endpoint functions that implement each role.
- `fork_mpst()` runs the endpoint functions as threads. The project says it was inspired by `sesh`. — [GitHub mpst_rust_github README](https://github.com/NicolasLagaillardie/mpst_rust_github)
- Features and requirements:
  - The `baking_atmp` feature adds "asynchronous" protocols.
  - The `checking` feature (top-down approach) requires the external KMC tool.
  - The `transport_*` features need openssl.
  - The minimum Rust version is 1.77.
  - The repository has 1,571 commits.
  — [README](https://github.com/NicolasLagaillardie/mpst_rust_github)
- The ECOOP 2022 paper defines affine multiparty session types (AMPST): MPST extended with affine channels and both explicit and implicit cancellation. The aim is that cancellation terminates independently running components and that communication does not stall after an error or an abrupt termination. — [Dagstuhl LIPIcs ECOOP 2022.4](https://drops.dagstuhl.de/opus/volltexte/2022/16232) (via search); [DARTS artifact 8.2.9](https://drops.dagstuhl.de/entities/document/10.4230/DARTS.8.2.9)
- The paper names "an inherent conflict between the affinity of Rust and the linearity of session types". — [MRG paper PDF](http://mrg.doc.ic.ac.uk/publications/affine-rust-programming-with-multiparty-session-types/main.pdf) (quoted via search)
- Publication details: LIPIcs vol. 222, pp. 4:1–4:29, DOI 10.4230/LIPIcs.ECOOP.2022.4. The artifact was published 2022-06-23 with a Docker image. — [Dagstuhl](https://drops.dagstuhl.de/opus/volltexte/2022/16232)

**Rumpsteak (Cutner, Yoshida, Vassor, PPoPP 2022, pp. 246–261, DOI 10.1145/3503221.3508404; arXiv 2112.12693)**
- Rumpsteak targets async/await code and aims for deadlock freedom by construction. The authors' framing: earlier Rust MPST libraries were synchronous (blocking) or binary-only, and none allowed arbitrary message reordering. — [ACM DL](https://dl.acm.org/doi/10.1145/3503221.3508404)
- It combines two checks:
  - k-multiparty compatibility (k-MC), a global safety check across all participants;
  - asynchronous multiparty session subtyping, a local check on one participant's optimisation.
  The authors also give a new subtyping algorithm that they describe as sound and decidable. — [MRG publication page](http://mrg.doc.ic.ac.uk/publications/deadlock-free-asynchronous-message-reordering-in-rust/) (via search)
- Reported performance: roughly 1.7–8.6x more efficient than three earlier Rust implementations, and able to express more examples. This is the authors' own figure, taken from a secondary summary. — [ORA Oxford](https://ora.ox.ac.uk/objects/uuid:e5a950a7-a536-4001-b2fa-525e81d6fc21); [MRG page](http://mrg.doc.ic.ac.uk/publications/deadlock-free-asynchronous-message-reordering-in-rust/)
- API, from the README:
  - roles and messages are declared with `#[derive(Roles)]`, `#[derive(Role)]` and `#[derive(Message)]`;
  - each role's protocol is a type alias marked `#[session]`, built from `Send` and `Receive`;
  - channels are wired with `#[route(...)]`;
  - roles run via `try_session` and are joined with `try_join!` on a `futures` executor.
  — [GitHub zakcutner/rumpsteak](https://github.com/zakcutner/rumpsteak)
- The `generate/` directory generates the Rumpsteak API from finite state machines. — [README](https://github.com/zakcutner/rumpsteak)
- Stated status: "work in progress", "the API is likely to dramatically change", not for production use. — [README](https://github.com/zakcutner/rumpsteak)
- There is a later timed-MPST follow-up, "Fearless Asynchronous Communications with Timed Multiparty Session Protocols" (arXiv 2406.19541). Only its title was seen. — [arXiv 2406.19541](https://arxiv.org/pdf/2406.19541)

**Ferrite (Chen, Balzer, Toninho, ECOOP 2022, LIPIcs 222, DOI 10.4230/LIPIcs.ECOOP.2022.22; arXiv 2009.13619 and 2205.06921)**
- Ferrite is a shallow embedding of session types in Rust. It supports both linear sessions and shared sessions, based on the calculus SILL_S, using a "judgmental embedding":
  - typing judgments track linear and shared resources;
  - typing rules are encoded as functions over judgments;
  - so a well-typed Rust program corresponds to a valid typing derivation.
  Shared sessions are acquired and released through adjoint modalities. — [ECOOP 2022 program page](https://2022.ecoop.org/details/ecoop-2022-papers/27/Ferrite-A-Judgmental-Embedding-of-Session-Types-in-Rust); [arXiv 2205.06921](https://arxiv.org/pdf/2205.06921) (via search)
- It claims to be the first embedding to support both linear and shared session types with protocol enforcement, while staying in safe Rust. — [CMU PDF](https://www.cs.cmu.edu/~balzers/publications/ferrite.pdf) (via search)
- It won ECOOP's Distinguished Artifact award (reusable). The artifact is DARTS 8.2.14. — [Dagstuhl artifact](https://drops.dagstuhl.de/entities/document/10.4230/DARTS.8.2.14)
- The README itself is minimal: 207 commits, with pointers to the paper and a work-in-progress book. — [GitHub ferrite-rs/ferrite](https://github.com/ferrite-rs/ferrite)

**Dialectic (Bolt Labs; Kenny Foner et al.)**
- Dialectic wraps async channels so that the protocol is checked at compile time. It is built on async/.await, with almost no runtime cost. Its tutorial admits that "error messages can be quite long, as they contain the full session type". — [lib.rs dialectic](https://lib.rs/crates/dialectic); [docs.rs tutorial](https://docs.rs/dialectic/latest/dialectic/tutorial/index.html) (via search)
- Last release: 0.4.1 in April 2021. — [crates.io](https://crates.io/crates/dialectic)

### Inferences
- **Affine typing, not linear typing, is the defining constraint for any Rust design.** Several independent sources converge on this: the `sesh` errors-as-values approach, the AMPST cancellation work, and Ferrite's continuation-style judgments. The practical pattern is to make the drop of a non-terminal endpoint observable to the peer as cancellation or an error. Compile-time completion cannot be guaranteed.
- **Async support in Rust has come either from external verification or from an async-first design.** Rumpsteak plus k-MC and subtyping checks is the first route; Dialectic and Ferrite are the second. A new async library can reuse Rumpsteak's split: check the global protocol outside rustc, and enforce local typestate in rustc.
- **Every crate has gone dormant after its paper.** That suggests research prototypes do not turn into maintained infrastructure on their own. A new library should own its maintenance story.
- **UNVERIFIED (background knowledge): `session-types` dropping.** The WGP 2015 paper reportedly discusses that an unfinished `Chan` can be dropped or leaked (`mem::forget`), so Rust provides only affine guarantees.
- **UNVERIFIED (background knowledge): `sesh` cancellation.** In `sesh`, dropping an endpoint reportedly makes the peer's next operation return an `Err` instead of blocking forever.
- **UNVERIFIED (background knowledge): Ferrite's design.** Ferrite reportedly uses a continuation-passing style in which programs never hold raw channel values. This hides the channel from the user and so prevents drops by construction. Ferrite reportedly runs on tokio.
- **UNVERIFIED (background knowledge): code generation.** Both Rumpsteak and mpstthree reportedly generate Rust from protocols via nuScr: global protocol, then projection to CFSMs, then Rust types.

### Gaps
- Exact benchmark tables, compile-time numbers and the stated-limitations sections of the Rumpsteak, MultiCrusty and Ferrite papers. The PDF hosts were unreachable; they need arxiv.org, mrg.doc.ic.ac.uk or drops.dagstuhl.de to be allowed.
- The COORDINATION 2020 "Implementing multiparty session types in Rust" paper. Only its PDF link was seen, at mrg.doc.ic.ac.uk.
- GitHub last-commit dates. The GitHub API was not enabled for these repos, so maintenance is judged from crates.io release dates only.
- The design of the `par` crate. It is the only crate with recent releases and was not researched.

## Protocol languages, toolchains, and API generation in other languages

### Takeaway
The dominant engineering pattern is "top-down" generation:
1. Write a global protocol in Scribble or nuScr.
2. Project it to local types or communicating finite state machines (CFSMs).
3. Generate a typed endpoint API in the host language.
4. Check statically what the host type system can express, and check the rest (chiefly linearity) at run time: "hybrid" verification.

Embedded alternatives that skip the external tool exist in Scala (Effpi) and OCaml (global protocol combinators).

### Cited Findings
- **Hybrid verification (Hu & Yoshida, FASE 2016).** "Hybrid Session Verification through Endpoint API Generation", LNCS 9633, pp. 401–418, DOI 10.1007/978-3-662-49665-7_24. It generates protocol-specific Java endpoint APIs from Scribble, with SMTP as the case study. The API is statically typed, and run-time checks cover the rest; together they give a "hybrid form of session safety". — [Springer](https://link.springer.com/chapter/10.1007/978-3-662-49665-7_24); [author PDF](https://www.doc.ic.ac.uk/~rhu/scribble/fase16.pdf)
- **nuScr.** An extensible toolchain for MPST protocols. It parses Scribble-style protocols into global types and projects them to local types or CFSMs for code generation. This is the paper "Communicating Finite State Machines and an Extensible Toolchain for Multiparty Session Types". — [ACM DL abstract](https://dl.acm.org/doi/abs/10.1007/978-3-030-86593-1_2); [Oxford MRG PDF](https://mrg.cs.ox.ac.uk/publications/communicating-finite-state-machines-and-an-extensible-toolchain-for-multiparty-session-types/main.pdf)
- **Scribble availability.** The MRG page says a research version of Scribble is available by contacting Raymond Hu. — [MRG Scribble page](http://mrg.doc.ic.ac.uk/tools/scribble/)
- **Effpi.** A Scala 3 embedded DSL with an actor API. It uses dependent function types to check functions against type-level protocol descriptions. — [Springer "Multiparty Session Typing, Embedded"](https://link.springer.com/chapter/10.1007/978-3-031-90643-5_8) (secondary)
- **Go (Castro-Perez et al.).** "Distributed programming using role-parametric session types in Go: statically-typed endpoint APIs for dynamically-instantiated communication structures". Only a bibliography entry was seen. — [Oxford MRG survey PDF](https://mrg.cs.ox.ac.uk/publications/programming_languages_implementations_with_mpst/main.pdf)
- **TypeScript (Miu et al.).** "Communication-safe web programming in TypeScript with routed multiparty session types". Only a bibliography entry was seen. — [Oxford MRG survey PDF](https://mrg.cs.ox.ac.uk/publications/programming_languages_implementations_with_mpst/main.pdf)
- **Yoshida's survey.** The overview "Programming Language Implementations with Multiparty Session Types" collects these implementations. — [Oxford MRG](https://mrg.cs.ox.ac.uk/publications/programming_languages_implementations_with_mpst/main.pdf); [ResearchGate](https://www.researchgate.net/publication/377770844_Programming_Language_Implementations_with_Multiparty_Session_Types)
- **Session-type implementations list.** The ABCD project keeps a list across languages. — [ABCD session implementations](https://groups.inf.ed.ac.uk/abcd/session-implementations.html)

### Inferences
- **Top-down generation plus a runtime check is the most deployable pattern for a multi-language or networked system.** The static API catches ordering errors. A small runtime monitor catches what the host type system cannot: linearity, reuse of stale states, and peers that are not type-checked at all, such as a remote party.
- **For a networked library this matters especially.** The remote peer is never type-checked by our compiler, so some runtime monitoring at the wire boundary is unavoidable whatever the static encoding.
- **UNVERIFIED (background knowledge): FASE 2016 runtime check.** The FASE 2016 runtime check reportedly marks each state object as used and throws on reuse. This is the canonical "linearity at run time" trick.
- **UNVERIFIED (background knowledge): Go (POPL 2019).** Reportedly the Go work handles role-parametric (indexed) protocols, a variable number of participants, via Pabble/Scribble.
- **UNVERIFIED (background knowledge): TypeScript (CC 2021).** Reportedly the TypeScript work uses a routed server to support browser peers that cannot connect to each other directly, and generates React-style APIs.
- **UNVERIFIED (background knowledge): OCaml (ECOOP 2020).** Reportedly "ocaml-mpst" embeds global protocols as OCaml combinators, using polymorphic variants and lenses, so no external tool is needed. Linearity is checked dynamically, or statically through a linear monad.

### Gaps
- The primary pages for Effpi (Scalas, Yoshida, Benussi, PLDI 2019), Go (Castro-Perez et al., POPL 2019), TypeScript (Miu et al., CC 2021) and OCaml (Imai et al., ECOOP 2020) were not retrieved. Their venues and years come from the assignment and were not confirmed this session.
- Links/FST was not researched.
- nuScr's venue: the assignment says CC 2021. The search result was an ACM/Springer DOI 10.1007/978-3-030-86593-1_2, which looks like a 2021 Springer LNCS volume (possibly FORTE 2021). The two disagree, so the venue needs verification.

## Lessons implementers report: ergonomics, compile times, error messages, static vs dynamic checking, typestate limits, recursion/branching

### Takeaway
The recurring lessons are:
- error messages that expose the encoding are the main usability cost;
- Rust's affinity means completion and liveness need runtime or cancellation semantics;
- recursion encodings (de Bruijn stacks) and n-ary branching are awkward at the type level, so macros and code generation are used to hide them;
- hybrid static-plus-runtime checking is the standard compromise.

Direct quantitative reports (compile times, for example) were not retrievable this session.

### Cited Findings
- **Error messages.** Dialectic's own tutorial warns that "error messages can be quite long, as they contain the full session type describing the channel". — [docs.rs dialectic tutorial](https://docs.rs/dialectic/latest/dialectic/tutorial/index.html) (via search)
- **Encoding leaks.** A secondary survey says Rust session-type errors are "notoriously difficult to interpret" because nested continuation types surface internal encoding names rather than protocol meaning. It also says macros such as Dialectic's `Session!` help readability but do not fix the errors. — [zylos.ai (secondary, 2026)](https://zylos.ai/research/2026-03-15-session-types-behavioral-types-safe-agent-communication/)
- **Affine vs linear.** The authors name an inherent conflict between Rust's affinity and session-type linearity. — [Lagaillardie et al. ECOOP 2022 PDF](http://mrg.doc.ic.ac.uk/publications/affine-rust-programming-with-multiparty-session-types/main.pdf) (via search)
- **Cancellation by design.** EGV-style cancellation is a deliberate design response to failure in `sesh`. — [arXiv 1909.05970](https://arxiv.org/abs/1909.05970)
- **Hybrid checking.** Static endpoint APIs plus run-time checks are the established pattern. — [Hu & Yoshida FASE 2016](https://www.doc.ic.ac.uk/~rhu/scribble/fase16.pdf)
- **Recursion encodings.** Type-level recursion in `session-types` needs explicit `enter`, `zero` and `succ` calls with Peano-indexed `Var`. This is a known ergonomic burden. — [session-types README](https://github.com/Munksgaard/session-types)
- **Typestate costs.** Plain typestate needs states that are known at compile time and few enough to write by hand. It needs a fair amount of code per state machine. Many generic states can increase compile time and binary size. — [minikin.me blog (secondary)](https://minikin.me/blog/typestate-in-rust/); [softwarepatternslexicon (secondary)](https://softwarepatternslexicon.com/rust/idiomatic-rust-patterns/the-typestate-pattern/)
- **Global checks are external.** Global properties such as deadlock freedom under reordering need an external decision procedure (k-MC via the KMC tool) rather than rustc. — [mpstthree README](https://github.com/NicolasLagaillardie/mpst_rust_github); [Rumpsteak ACM abstract](https://dl.acm.org/doi/10.1145/3503221.3508404)
- **Production readiness.** Rumpsteak's README warns against production use, and its API is expected to change. — [Rumpsteak README](https://github.com/zakcutner/rumpsteak)

### Inferences
These are design lessons for a new async Rust library, drawn from the findings above.
1. **Keep the global protocol small and explicit, outside the type system where possible.** Generate or hand-write per-role typestate for the few states that exist, and avoid deep generic nesting. This keeps error messages and compile times manageable.
2. **Treat drop and future-cancellation as protocol events.** In async Rust a future can be dropped at any `.await`, which is an implicit cancellation point. AMPST and `sesh` both model cancellation explicitly. The peer should get an error rather than hang, ideally with a timeout.
3. **Put a runtime monitor at the network boundary.** The remote party is untyped from our side, so validate every incoming message against the expected local state (the hybrid verification lesson).
4. **Prefer flat state enums or a small number of typestate structs over Peano-encoded recursion.** Loops are better expressed as ordinary Rust loops over a state that is re-entered.
5. **Do not depend on a research crate.** None is maintained. Borrow the ideas, not the dependency.

### Gaps
- No primary source was retrieved with measured compile-time or binary-size impact for Rust session-type crates.
- The papers' own "limitations / future work" sections could not be read because the PDF hosts were blocked.
- No source was found on how any of these libraries behave when a tokio task holding an endpoint is aborted mid-await, specifically as opposed to thread panic. That is relevant to async cancellation safety and should be checked in the Rumpsteak and Ferrite sources if network access is widened.
