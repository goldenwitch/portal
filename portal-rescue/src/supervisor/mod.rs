mod boot;
mod config;
mod endpoint;
mod network;
mod process;
mod stage;
mod state;

use std::{error::Error, path::Path};

pub use boot::{BootSupervisor, SupervisorError};
pub use config::Config;
use config::CONFIG_PATH;
use endpoint::EndpointOutcome;
pub use state::RescueState;

pub async fn run() -> Result<(), Box<dyn Error + Send + Sync>> {
    let config = Config::load(Path::new(CONFIG_PATH))?;
    stage::emit("PORTAL_SUPERVISOR_READY=1");
    stage::emit("PORTAL_INITRAMFS_READY=1");
    let supervisor = BootSupervisor::new(config.network_wait_seconds, config.accept_wait_seconds);
    supervisor.startup()?;
    network::start();

    loop {
        let leases = network::wait_for_network(&config, &supervisor).await?;
        let announce = network::announce_address(&config, &leases)?;
        stage::emit(format!("PORTAL_RESCUE_ANNOUNCE={announce}"));
        supervisor.launch_endpoint()?;

        let result = endpoint::run_once(&config, &announce).await;
        let outcome = match result {
            Ok(outcome) => outcome,
            Err(error) => {
                stage::emit(format!("PORTAL_RESCUE_ERROR={error}"));
                EndpointOutcome {
                    status: 127,
                    accepted: false,
                }
            }
        };
        supervisor.endpoint_finished(outcome.status, outcome.accepted)?;
    }
}
