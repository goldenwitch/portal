------------------------------ MODULE PortalChannel ------------------------------
EXTENDS Naturals, FiniteSets

CONSTANTS Generations, Rounds, RequiredRounds, Domains, Ids, Endpoints

NoGeneration == 0
NoRound == 0

VARIABLES generation, round, streak
vars == <<generation, round, streak>>

Init ==
    /\ generation = NoGeneration
    /\ round = NoRound
    /\ streak = 0

Reset ==
    /\ generation' = NoGeneration
    /\ round' = NoRound
    /\ streak' = 0

Duplicate(g, r) ==
    /\ g \in Generations
    /\ r \in Rounds
    /\ generation = g
    /\ round = r
    /\ UNCHANGED vars

Contiguous(g, r) ==
    /\ g \in Generations
    /\ r \in Rounds
    /\ generation = g
    /\ round # NoRound
    /\ r = round + 1
    /\ generation' = g
    /\ round' = r
    /\ streak' = IF streak < RequiredRounds THEN streak + 1 ELSE RequiredRounds

NewSequence(g, r) ==
    /\ g \in Generations
    /\ r \in Rounds
    /\ ~ (generation = g /\ round = r)
    /\ ~ (generation = g /\ round # NoRound /\ r = round + 1)
    /\ generation' = g
    /\ round' = r
    /\ streak' = 1

Next ==
    Reset
    \/ (\E g \in Generations, r \in Rounds :
            Duplicate(g, r) \/ Contiguous(g, r) \/ NewSequence(g, r))
    \/ UNCHANGED vars

Spec == Init /\ [][Next]_vars

Complete == streak >= RequiredRounds

TypeOK ==
    /\ generation \in Generations \cup {NoGeneration}
    /\ round \in Rounds \cup {NoRound}
    /\ streak \in Nat
    /\ streak <= RequiredRounds

ContinuitySafety ==
    /\ (streak = 0 => (generation = NoGeneration /\ round = NoRound))
    /\ (streak > 0 => (generation # NoGeneration /\ round # NoRound))
    /\ (Complete => (streak = RequiredRounds))

Nonce(roundValue, generationValue, endpoint) ==
    <<roundValue, generationValue, endpoint>>

AAD(domain, id, endpoint) ==
    <<domain, id, endpoint>>

NonceInjective ==
    \A r1, r2 \in Rounds, g1, g2 \in Generations, e1, e2 \in Endpoints :
        Nonce(r1, g1, e1) = Nonce(r2, g2, e2)
            => /\ r1 = r2
               /\ g1 = g2
               /\ e1 = e2

AADBindsIdentity ==
    \A d1, d2 \in Domains, i1, i2 \in Ids, e1, e2 \in Endpoints :
        (d1 # d2 \/ i1 # i2 \/ e1 # e2)
            => AAD(d1, i1, e1) # AAD(d2, i2, e2)

THEOREM Spec => []TypeOK
THEOREM Spec => []ContinuitySafety

=============================================================================
