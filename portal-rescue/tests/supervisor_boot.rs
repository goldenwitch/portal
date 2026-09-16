use std::sync::Arc;

use portal_rescue::supervisor::{
    BootJournalEvent, BootPhase, BootStatus, BootSupervisor, InMemoryBootJournal, Mode, RescueState,
};

fn phases(journal: &InMemoryBootJournal) -> Vec<BootPhase> {
    journal
        .entries()
        .into_iter()
        .filter_map(|entry| match entry.event {
            BootJournalEvent::Phase(phase) => Some(phase),
            BootJournalEvent::StatusChanged(_) | BootJournalEvent::FailureOccurred(_) => None,
        })
        .collect()
}

#[tokio::test]
async fn production_timeout_restarts_without_poweroff() {
    let journal = Arc::new(InMemoryBootJournal::default());
    let supervisor = BootSupervisor::new(journal.clone(), Mode::Production, 2, 3);

    assert!(supervisor.start().await.expect("start supervisor"));
    assert!(!supervisor.start().await.expect("idempotent start"));
    supervisor.startup().expect("enter network acquisition");
    supervisor
        .network_observation(0, 0)
        .expect("record network wait");
    supervisor
        .network_observation(2, 0)
        .expect("record bounded network retry");
    supervisor
        .network_observation(0, 1)
        .expect("recover from a later lease");
    supervisor
        .launch_endpoint(false)
        .expect("launch production endpoint");
    supervisor
        .endpoint_finished(124, false, false)
        .expect("record endpoint timeout");

    let phases = phases(&journal);
    assert!(phases.contains(&BootPhase::NetworkTimeout { seconds: 2 }));
    assert!(phases.contains(&BootPhase::NetworkReady { leases: 1 }));
    assert!(phases.contains(&BootPhase::EndpointAcceptTimeout { seconds: 3 }));
    assert!(phases.contains(&BootPhase::Restart));
    assert!(!phases.contains(&BootPhase::Poweroff));
    assert_eq!(supervisor.status(), BootStatus::Running);
    assert_eq!(supervisor.phase(), RescueState::AcquiringNetwork);
}

#[tokio::test]
async fn accepted_production_session_is_journaled_once_and_restarts() {
    let journal = Arc::new(InMemoryBootJournal::default());
    let supervisor = BootSupervisor::new(journal.clone(), Mode::Production, 10, 10);

    supervisor.start().await.expect("start supervisor");
    supervisor.startup().expect("enter network acquisition");
    supervisor
        .network_observation(0, 1)
        .expect("acquire network");
    supervisor.launch_endpoint(false).expect("launch endpoint");
    supervisor
        .endpoint_finished(0, true, true)
        .expect("complete accepted session");

    let phases = phases(&journal);
    assert!(phases.contains(&BootPhase::RescueReturn { status: 0 }));
    assert!(phases.contains(&BootPhase::Restart));
    assert_eq!(supervisor.phase(), RescueState::AcquiringNetwork);
    assert_eq!(
        journal
            .entries()
            .iter()
            .filter(|entry| entry.event == BootJournalEvent::StatusChanged(BootStatus::Running))
            .count(),
        1
    );
}

#[test]
fn accepted_sessions_are_not_bounded_by_pre_accept_timeout() {
    let journal = Arc::new(InMemoryBootJournal::default());
    let supervisor = BootSupervisor::new(journal, Mode::Production, 10, 1);

    supervisor.startup().expect("enter network acquisition");
    supervisor
        .network_observation(0, 1)
        .expect("acquire network");
    supervisor.launch_endpoint(false).expect("launch endpoint");
    supervisor
        .endpoint_finished(0, true, true)
        .expect("accepted session completes beyond wait window");
    assert_eq!(supervisor.phase(), RescueState::AcquiringNetwork);
}

#[tokio::test]
async fn boot_proof_reaches_poweroff_contract() {
    let journal = Arc::new(InMemoryBootJournal::default());
    let supervisor = BootSupervisor::new(journal.clone(), Mode::BootProof, 10, 10);

    supervisor.start().await.expect("start supervisor");
    supervisor.startup().expect("enter network acquisition");
    supervisor
        .network_observation(0, 1)
        .expect("acquire network");
    supervisor
        .launch_endpoint(true)
        .expect("launch proof endpoint");
    supervisor
        .endpoint_finished(0, true, false)
        .expect("record proof success");

    let phases = phases(&journal);
    assert!(phases.contains(&BootPhase::NetworkBootProof { success: true }));
    assert!(phases.contains(&BootPhase::BootProof { success: true }));
    assert!(phases.contains(&BootPhase::Poweroff));
    assert_eq!(supervisor.phase(), RescueState::ProofShutdown);
    assert_eq!(supervisor.status(), BootStatus::Running);

    supervisor
        .shutdown()
        .await
        .expect("complete proof lifecycle");
    supervisor
        .wait_for(BootStatus::Completed)
        .await
        .expect("observe completed lifecycle");
}

#[tokio::test]
async fn session_proof_timeout_powers_off_and_failure_is_journaled() {
    let journal = Arc::new(InMemoryBootJournal::default());
    let supervisor = BootSupervisor::new(journal.clone(), Mode::SessionProof, 10, 4);

    let wait_for_running = supervisor.wait_for(BootStatus::Running);
    supervisor.start().await.expect("start supervisor");
    wait_for_running.await.expect("observe running lifecycle");
    supervisor.startup().expect("enter network acquisition");
    supervisor
        .network_observation(0, 1)
        .expect("acquire network");
    supervisor
        .launch_endpoint(true)
        .expect("launch proof endpoint");
    supervisor
        .endpoint_finished(124, false, false)
        .expect("record proof timeout");

    let phases = phases(&journal);
    assert!(phases.contains(&BootPhase::EndpointAcceptTimeout { seconds: 4 }));
    assert!(phases.contains(&BootPhase::BootProof { success: false }));
    assert!(phases.contains(&BootPhase::Poweroff));

    supervisor
        .fail("proof timeout")
        .await
        .expect("journal failure");
    assert_eq!(supervisor.status(), BootStatus::Failed);
    assert!(journal.entries().iter().any(|entry| {
        entry.event == BootJournalEvent::FailureOccurred("proof timeout".to_owned())
    }));
}
