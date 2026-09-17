------------------------------- MODULE BoardQuorum -------------------------------
EXTENDS Naturals, FiniteSets

CONSTANTS Endpoints, Candidates, Published, Quorum
NoCandidate == "NoCandidate"

VARIABLES current, confirmations, selected
vars == <<current, confirmations, selected>>

Init ==
    /\ current = [e \in Endpoints |-> NoCandidate]
    /\ confirmations = {}
    /\ selected = NoCandidate

Post(e, candidate) ==
    /\ selected = NoCandidate
    /\ e \in Endpoints
    /\ candidate \in Candidates
    /\ current' = [current EXCEPT ![e] = candidate]
    /\ UNCHANGED <<confirmations, selected>>

Confirm(e) ==
    /\ selected = NoCandidate
    /\ e \in Endpoints
    /\ current[e] = Published
    /\ Cardinality(confirmations) < Quorum
    /\ confirmations' = confirmations \cup {e}
    /\ UNCHANGED <<current, selected>>

Matching(candidate) == {e \in Endpoints : current[e] = candidate}
Eligible == {candidate \in Candidates : Cardinality(Matching(candidate)) >= Quorum}

Freshest(candidate) ==
    \A other \in Eligible :
        candidate.generation > other.generation
        \/ (candidate.generation = other.generation
            /\ candidate.round >= other.round)

Resolve(candidate) ==
    /\ selected = NoCandidate
    /\ candidate \in Eligible
    /\ Freshest(candidate)
    /\ selected' = candidate
    /\ UNCHANGED <<current, confirmations>>

Next ==
    (\E e \in Endpoints, candidate \in Candidates : Post(e, candidate))
    \/ (\E e \in Endpoints : Confirm(e))
    \/ (\E candidate \in Candidates : Resolve(candidate))
    \/ UNCHANGED vars

Spec == Init /\ [][Next]_vars

TypeOK ==
    /\ current \in [Endpoints -> (Candidates \cup {NoCandidate})]
    /\ confirmations \subseteq Endpoints
    /\ selected \in Candidates \cup {NoCandidate}

QuorumSafety ==
    /\ Quorum \in 1..Cardinality(Endpoints)
    /\ Cardinality(confirmations) <= Quorum
    /\ (selected # NoCandidate => selected \in Eligible)

THEOREM Spec => []TypeOK
THEOREM Spec => []QuorumSafety

=============================================================================
