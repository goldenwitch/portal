mod boot;
mod config;
mod endpoint;
mod network;
mod process;
mod stage;
mod state;

use std::{error::Error, path::Path, sync::Arc, time::Duration};

pub use boot::{
    BootJournal, BootJournalEvent, BootPhase, BootStatus, BootSupervisor, InMemoryBootJournal,
    JournalEntry, JournalError, SupervisorError,
};
use config::CONFIG_PATH;
pub use config::{Config, Mode};
use endpoint::EndpointOutcome;
use stage::StageJournal;
pub use state::RescueState;
use tokio::time::sleep;

pub async fn run() -> Result<(), Box<dyn Error + Send + Sync>> {
    let config = Config::load(Path::new(CONFIG_PATH))?;
    stage::emit("PORTAL_SUPERVISOR_READY=1");
    if config.target_recovery {
        stage::emit("PORTAL_TARGET_RECOVERY=1");
    }
    stage::emit("PORTAL_INITRAMFS_READY=1");
    let supervisor = BootSupervisor::new(
        Arc::new(StageJournal),
        config.mode,
        config.network_wait_seconds,
        config.accept_wait_seconds,
    );
    supervisor.start().await?;
    supervisor.startup()?;
    network::start();

    loop {
        let leases = network::wait_for_network(&config, &supervisor).await?;
        let announce = network::announce_address(&config, &leases)?;
        stage::emit(format!("PORTAL_RESCUE_ANNOUNCE={announce}"));
        let proof = !matches!(config.mode, Mode::Production);
        supervisor.launch_endpoint(proof)?;

        let result = endpoint::run_once(&config, &announce).await;
        let outcome = match result {
            Ok(outcome) => outcome,
            Err(error) => {
                stage::emit(format!("PORTAL_RESCUE_ERROR={error}"));
                EndpointOutcome {
                    status: 127,
                    ready: false,
                    accepted: false,
                }
            }
        };
        supervisor.endpoint_finished(outcome.status, outcome.ready, outcome.accepted)?;

        if proof {
            supervisor.shutdown().await?;
            process::poweroff().await;
            return Ok(());
        }
        sleep(Duration::from_secs(1)).await;
    }
}
