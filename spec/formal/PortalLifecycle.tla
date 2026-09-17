----------------------------- MODULE PortalLifecycle -----------------------------
EXTENDS Naturals

CONSTANTS RendezvousValues, Profiles

NoRendezvous == "NoRendezvous"
NoProfile == "NoProfile"
Phases == {"Ready", "WakeNegotiation", "TunnelHandshake", "RescueSession", "ProtocolSession"}

VARIABLES phase, rendezvous, profile
vars == <<phase, rendezvous, profile>>

Init ==
    /\ phase = "Ready"
    /\ rendezvous = NoRendezvous
    /\ profile = NoProfile

Negotiate(r) ==
    /\ phase = "Ready"
    /\ r \in RendezvousValues
    /\ phase' = "WakeNegotiation"
    /\ rendezvous' = r
    /\ UNCHANGED profile

BeginTunnel ==
    /\ phase = "WakeNegotiation"
    /\ phase' = "TunnelHandshake"
    /\ UNCHANGED <<rendezvous, profile>>

BindProfile(p) ==
    /\ phase = "TunnelHandshake"
    /\ p \in Profiles
    /\ phase' = "ProtocolSession"
    /\ profile' = p
    /\ UNCHANGED rendezvous

Establish ==
    /\ phase = "TunnelHandshake"
    /\ phase' = "RescueSession"
    /\ UNCHANGED <<rendezvous, profile>>

Next ==
    (\E r \in RendezvousValues : Negotiate(r))
    \/ BeginTunnel
    \/ Establish
    \/ (\E p \in Profiles : BindProfile(p))

Spec == Init /\ [][Next]_vars

TypeOK ==
    /\ phase \in Phases
    /\ rendezvous \in RendezvousValues \cup {NoRendezvous}
    /\ profile \in Profiles \cup {NoProfile}

ProtocolSafety ==
    /\ (phase = "Ready" => (rendezvous = NoRendezvous /\ profile = NoProfile))
    /\ (phase = "WakeNegotiation" => (rendezvous # NoRendezvous /\ profile = NoProfile))
    /\ (phase = "TunnelHandshake" => (rendezvous # NoRendezvous /\ profile = NoProfile))
    /\ (phase = "RescueSession" => (rendezvous # NoRendezvous /\ profile = NoProfile))
    /\ (phase = "ProtocolSession" => (rendezvous # NoRendezvous /\ profile # NoProfile))

THEOREM Spec => []TypeOK
THEOREM Spec => []ProtocolSafety

=============================================================================
