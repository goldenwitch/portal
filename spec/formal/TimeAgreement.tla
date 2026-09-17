----------------------------- MODULE TimeAgreement -----------------------------
EXTENDS Naturals

CONSTANTS Nonces, Roles, LocalTimes, AgreementValues, ActionValues
NoAgreement == "NoAgreement"
NoAcceptance == "NoAcceptance"

VARIABLES agreement, accepted
vars == <<agreement, accepted>>

AgreementValid(a) ==
    a \in AgreementValues

Window(a, role, local) ==
    LET offset ==
            IF role = "Operator"
            THEN a.operatorOffset
            ELSE a.endpointOffset
        shared == local + offset
    IN [earliest |-> shared - a.uncertainty,
        latest |-> shared + a.uncertainty]

ActionFits(a, role, local, action) ==
    LET window == Window(a, role, local)
    IN /\ action.sessionNonce = a.sessionNonce
       /\ action.expires <= a.validUntil
       /\ window.earliest >= action.notBefore
       /\ window.latest <= action.expires

Init ==
    /\ agreement = NoAgreement
    /\ accepted = NoAcceptance

Establish(a) ==
    /\ agreement = NoAgreement
    /\ a \in AgreementValues
    /\ agreement' = a
    /\ UNCHANGED accepted

AcceptAction(a, role, local, action) ==
    /\ agreement = a
    /\ role \in Roles
    /\ local \in LocalTimes
    /\ action \in ActionValues
    /\ ActionFits(a, role, local, action)
    /\ accepted' = [agreement |-> a, role |-> role, local |-> local, action |-> action]
    /\ UNCHANGED agreement

Next ==
    (\E a \in AgreementValues : Establish(a))
    \/ (\E a \in AgreementValues, role \in Roles, local \in LocalTimes,
            action \in ActionValues : AcceptAction(a, role, local, action))
    \/ UNCHANGED vars

Spec == Init /\ [][Next]_vars

AcceptedSafety ==
    IF accepted = NoAcceptance
    THEN TRUE
    ELSE ActionFits(accepted.agreement, accepted.role, accepted.local, accepted.action)

AgreementWellFormed ==
    agreement = NoAgreement \/ AgreementValid(agreement)

TypeOK ==
    /\ agreement = NoAgreement \/ agreement \in AgreementValues
    /\ accepted = NoAcceptance
        \/ /\ accepted.agreement \in AgreementValues
           /\ accepted.role \in Roles
           /\ accepted.local \in LocalTimes
           /\ accepted.action \in ActionValues

THEOREM Spec => []TypeOK
THEOREM Spec => []AgreementWellFormed
THEOREM Spec => []AcceptedSafety

=============================================================================
