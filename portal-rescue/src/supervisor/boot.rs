use std::{error::Error, fmt, sync::Mutex};

use super::{
    stage,
    state::{InvalidTransition, RescueState, StateMachine},
};

#[derive(Debug)]
pub enum SupervisorError {
    InvalidTransition(InvalidTransition),
    Lifecycle(String),
}

impl fmt::Display for SupervisorError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidTransition(error) => error.fmt(formatter),
            Self::Lifecycle(error) => formatter.write_str(error),
        }
    }
}

impl Error for SupervisorError {}

impl From<InvalidTransition> for SupervisorError {
    fn from(error: InvalidTransition) -> Self {
        Self::InvalidTransition(error)
    }
}

pub struct BootSupervisor {
    phase: Mutex<StateMachine>,
    network_wait_seconds: u64,
    accept_wait_seconds: u64,
}

impl BootSupervisor {
    pub fn new(network_wait_seconds: u64, accept_wait_seconds: u64) -> Self {
        Self {
            phase: Mutex::new(StateMachine::new()),
            network_wait_seconds,
            accept_wait_seconds,
        }
    }

    pub fn startup(&self) -> Result<(), SupervisorError> {
        self.transition(RescueState::AcquiringNetwork)
    }

    pub fn network_observation(
        &self,
        attempt: u64,
        lease_count: usize,
    ) -> Result<(), SupervisorError> {
        if lease_count > 0 {
            self.transition(RescueState::NetworkReady)?;
            stage::emit("PORTAL_NETWORK_READY=1");
            return Ok(());
        }
        if attempt >= self.network_wait_seconds {
            stage::emit(format!(
                "PORTAL_NETWORK_TIMEOUT=1 seconds={}",
                self.network_wait_seconds
            ));
            stage::emit("PORTAL_NETWORK_RETRY=1");
            self.transition(RescueState::Retrying)?;
            self.transition(RescueState::AcquiringNetwork)
        } else {
            stage::emit(format!("PORTAL_NETWORK_WAITING=1 attempt={attempt}"));
            Ok(())
        }
    }

    pub fn launch_endpoint(&self) -> Result<(), SupervisorError> {
        self.transition(RescueState::LaunchingEndpoint)?;
        stage::emit("PORTAL_RESCUE_LAUNCH=1");
        self.transition(RescueState::WaitingForOperator)
    }

    pub fn endpoint_finished(&self, status: i32, accepted: bool) -> Result<(), SupervisorError> {
        if status == 124 && !accepted {
            stage::emit(format!(
                "PORTAL_RESCUE_ACCEPT_TIMEOUT=1 seconds={}",
                self.accept_wait_seconds
            ));
        }
        if status == 0 {
            self.transition(RescueState::SessionComplete)?;
            stage::emit("PORTAL_RESCUE_RETURN=success");
        } else {
            stage::emit(format!("PORTAL_RESCUE_RETURN=failure status={status}"));
        }
        stage::emit("PORTAL_RESCUE_RESTART=1");
        self.transition(RescueState::Retrying)?;
        self.transition(RescueState::AcquiringNetwork)
    }

    fn transition(&self, next: RescueState) -> Result<(), SupervisorError> {
        self.phase
            .lock()
            .map_err(|_| SupervisorError::Lifecycle("phase lock poisoned".to_owned()))?
            .transition(next)?;
        stage::emit(format!("PORTAL_SUPERVISOR_STATE={}", next.label()));
        Ok(())
    }
}
