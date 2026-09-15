use std::{
    error::Error,
    fmt,
    sync::{Arc, Mutex},
};

use tokio::sync::watch;

use super::{
    config::Mode,
    state::{InvalidTransition, RescueState, StateMachine},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BootStatus {
    Stopped,
    Running,
    Completed,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BootPhase {
    State(RescueState),
    NetworkWaiting { attempt: u64 },
    NetworkTimeout { seconds: u64 },
    NetworkRetry,
    NetworkReady { leases: usize },
    EndpointLaunch { proof: bool },
    EndpointAcceptTimeout { seconds: u64 },
    RescueReturn { status: i32 },
    Restart,
    NetworkBootProof { success: bool },
    BootProof { success: bool },
    Poweroff,
}

impl BootPhase {
    pub fn marker(&self) -> Option<String> {
        match self {
            Self::State(state) => Some(format!("PORTAL_SUPERVISOR_STATE={}", state.label())),
            Self::NetworkWaiting { attempt } => {
                Some(format!("PORTAL_NETWORK_WAITING=1 attempt={attempt}"))
            }
            Self::NetworkTimeout { seconds } => {
                Some(format!("PORTAL_NETWORK_TIMEOUT=1 seconds={seconds}"))
            }
            Self::NetworkRetry => Some("PORTAL_NETWORK_RETRY=1".to_owned()),
            Self::NetworkReady { .. } => Some("PORTAL_NETWORK_READY=1".to_owned()),
            Self::EndpointLaunch { proof } => Some(if *proof {
                "PORTAL_ENDPOINT_LAUNCH=1".to_owned()
            } else {
                "PORTAL_RESCUE_LAUNCH=1".to_owned()
            }),
            Self::EndpointAcceptTimeout { seconds } => {
                Some(format!("PORTAL_RESCUE_ACCEPT_TIMEOUT=1 seconds={seconds}"))
            }
            Self::RescueReturn { status: 0 } => Some("PORTAL_RESCUE_RETURN=success".to_owned()),
            Self::RescueReturn { status } => {
                Some(format!("PORTAL_RESCUE_RETURN=failure status={status}"))
            }
            Self::Restart => Some("PORTAL_RESCUE_RESTART=1".to_owned()),
            Self::NetworkBootProof { success: true } => {
                Some("PORTAL_NETWORK_BOOT_PROOF=ok".to_owned())
            }
            Self::NetworkBootProof { success: false } => {
                Some("PORTAL_NETWORK_BOOT_PROOF=failed".to_owned())
            }
            Self::BootProof { success: true } => Some("PORTAL_BOOT_PROOF=ok".to_owned()),
            Self::BootProof { success: false } => Some("PORTAL_BOOT_PROOF=failed".to_owned()),
            Self::Poweroff => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BootJournalEvent {
    StatusChanged(BootStatus),
    FailureOccurred(String),
    Phase(BootPhase),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JournalEntry {
    pub position: u64,
    pub event: BootJournalEvent,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JournalError(String);

impl fmt::Display for JournalError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl Error for JournalError {}

pub trait BootJournal: Send + Sync + 'static {
    fn append(&self, event: BootJournalEvent) -> Result<u64, JournalError>;
}

#[derive(Debug, Default)]
pub struct InMemoryBootJournal {
    entries: Mutex<Vec<JournalEntry>>,
}

impl InMemoryBootJournal {
    pub fn entries(&self) -> Vec<JournalEntry> {
        self.entries
            .lock()
            .expect("in-memory journal lock poisoned")
            .clone()
    }
}

impl BootJournal for InMemoryBootJournal {
    fn append(&self, event: BootJournalEvent) -> Result<u64, JournalError> {
        let mut entries = self
            .entries
            .lock()
            .map_err(|_| JournalError("in-memory journal lock poisoned".to_owned()))?;
        let position = entries.len() as u64 + 1;
        entries.push(JournalEntry { position, event });
        Ok(position)
    }
}

#[derive(Debug)]
pub enum SupervisorError {
    InvalidTransition(InvalidTransition),
    InvalidLifecycle(String),
    Journal(JournalError),
}

impl fmt::Display for SupervisorError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidTransition(error) => error.fmt(formatter),
            Self::InvalidLifecycle(error) => formatter.write_str(error),
            Self::Journal(error) => error.fmt(formatter),
        }
    }
}

impl Error for SupervisorError {}

impl From<InvalidTransition> for SupervisorError {
    fn from(error: InvalidTransition) -> Self {
        Self::InvalidTransition(error)
    }
}

impl From<JournalError> for SupervisorError {
    fn from(error: JournalError) -> Self {
        Self::Journal(error)
    }
}

pub struct BootSupervisor<J: BootJournal> {
    journal: Arc<J>,
    status: Mutex<BootStatus>,
    status_signal: watch::Sender<BootStatus>,
    phase: Mutex<StateMachine>,
    mode: Mode,
    network_wait_seconds: u64,
    accept_wait_seconds: u64,
}

impl<J: BootJournal> BootSupervisor<J> {
    pub fn new(
        journal: Arc<J>,
        mode: Mode,
        network_wait_seconds: u64,
        accept_wait_seconds: u64,
    ) -> Self {
        let (status_signal, _) = watch::channel(BootStatus::Stopped);
        Self {
            journal,
            status: Mutex::new(BootStatus::Stopped),
            status_signal,
            phase: Mutex::new(StateMachine::new()),
            mode,
            network_wait_seconds,
            accept_wait_seconds,
        }
    }

    pub fn status(&self) -> BootStatus {
        *self.status.lock().expect("supervisor status lock poisoned")
    }

    pub fn phase(&self) -> RescueState {
        self.phase
            .lock()
            .expect("supervisor phase lock poisoned")
            .state()
    }

    pub async fn wait_for(&self, target: BootStatus) -> Result<(), SupervisorError> {
        let mut receiver = self.status_signal.subscribe();
        loop {
            if *receiver.borrow() == target {
                return Ok(());
            }
            receiver.changed().await.map_err(|_| {
                SupervisorError::InvalidLifecycle("status signal closed".to_owned())
            })?;
        }
    }

    pub async fn start(&self) -> Result<bool, SupervisorError> {
        self.transition_status(BootStatus::Running)
    }

    pub async fn shutdown(&self) -> Result<bool, SupervisorError> {
        self.transition_status(BootStatus::Completed)
    }

    pub async fn fail(&self, error: impl Into<String>) -> Result<(), SupervisorError> {
        let error = error.into();
        let mut status = self
            .status
            .lock()
            .map_err(|_| SupervisorError::InvalidLifecycle("status lock poisoned".to_owned()))?;
        if matches!(*status, BootStatus::Stopped | BootStatus::Running) {
            *status = BootStatus::Failed;
            self.journal
                .append(BootJournalEvent::StatusChanged(BootStatus::Failed))?;
            self.status_signal.send_replace(BootStatus::Failed);
        }
        self.journal
            .append(BootJournalEvent::FailureOccurred(error))?;
        Ok(())
    }

    pub fn startup(&self) -> Result<(), SupervisorError> {
        self.transition_phase(RescueState::AcquiringNetwork)
    }

    pub fn network_observation(
        &self,
        attempt: u64,
        lease_count: usize,
    ) -> Result<(), SupervisorError> {
        if lease_count > 0 {
            self.transition_phase(RescueState::NetworkReady)?;
            return self.record_phase(BootPhase::NetworkReady {
                leases: lease_count,
            });
        }
        if attempt >= self.network_wait_seconds {
            self.record_phase(BootPhase::NetworkTimeout {
                seconds: self.network_wait_seconds,
            })?;
            self.record_phase(BootPhase::NetworkRetry)?;
            self.transition_phase(RescueState::Retrying)?;
            self.transition_phase(RescueState::AcquiringNetwork)
        } else {
            self.record_phase(BootPhase::NetworkWaiting { attempt })
        }
    }

    pub fn launch_endpoint(&self, proof: bool) -> Result<(), SupervisorError> {
        self.transition_phase(RescueState::LaunchingEndpoint)?;
        self.record_phase(BootPhase::EndpointLaunch { proof })?;
        self.transition_phase(RescueState::WaitingForOperator)
    }

    pub fn endpoint_finished(
        &self,
        status: i32,
        ready: bool,
        accepted: bool,
    ) -> Result<(), SupervisorError> {
        if !matches!(self.mode, Mode::Production) {
            let success = match self.mode {
                Mode::BootProof => ready,
                Mode::SessionProof => status == 0,
                Mode::Production => false,
            };
            if matches!(self.mode, Mode::SessionProof) && status == 124 && !accepted {
                self.record_phase(BootPhase::EndpointAcceptTimeout {
                    seconds: self.accept_wait_seconds,
                })?;
            }
            if matches!(self.mode, Mode::BootProof) {
                self.record_phase(BootPhase::NetworkBootProof { success })?;
            }
            self.record_phase(BootPhase::BootProof { success })?;
            self.transition_phase(RescueState::ProofShutdown)?;
            return self.record_phase(BootPhase::Poweroff);
        }

        if status == 124 && !accepted {
            self.record_phase(BootPhase::EndpointAcceptTimeout {
                seconds: self.accept_wait_seconds,
            })?;
        }
        self.record_phase(BootPhase::RescueReturn { status })?;
        if status == 0 {
            self.transition_phase(RescueState::SessionComplete)?;
        }
        self.record_phase(BootPhase::Restart)?;
        self.transition_phase(RescueState::Retrying)?;
        self.transition_phase(RescueState::AcquiringNetwork)
    }

    fn transition_status(&self, next: BootStatus) -> Result<bool, SupervisorError> {
        let mut status = self
            .status
            .lock()
            .map_err(|_| SupervisorError::InvalidLifecycle("status lock poisoned".to_owned()))?;
        if *status == next {
            return Ok(false);
        }
        let valid = matches!(
            (*status, next),
            (BootStatus::Stopped, BootStatus::Running)
                | (BootStatus::Running, BootStatus::Completed)
                | (BootStatus::Stopped, BootStatus::Failed)
                | (BootStatus::Running, BootStatus::Failed)
                | (BootStatus::Failed, BootStatus::Completed)
        );
        if !valid {
            return Err(SupervisorError::InvalidLifecycle(format!(
                "invalid supervisor status transition: {:?} -> {:?}",
                *status, next
            )));
        }
        *status = next;
        self.journal.append(BootJournalEvent::StatusChanged(next))?;
        self.status_signal.send_replace(next);
        Ok(true)
    }

    fn transition_phase(&self, next: RescueState) -> Result<(), SupervisorError> {
        self.phase
            .lock()
            .map_err(|_| SupervisorError::InvalidLifecycle("phase lock poisoned".to_owned()))?
            .transition(next)?;
        self.record_phase(BootPhase::State(next))
    }

    fn record_phase(&self, phase: BootPhase) -> Result<(), SupervisorError> {
        self.journal.append(BootJournalEvent::Phase(phase))?;
        Ok(())
    }
}
