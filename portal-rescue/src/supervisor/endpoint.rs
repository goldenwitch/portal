use std::{
    error::Error,
    io,
    process::ExitStatus,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::{Duration, Instant},
};

use tokio::{
    io::{AsyncBufReadExt, AsyncRead, BufReader},
    process::Child,
    task::JoinHandle,
    time::sleep,
};

use super::{config::Config, process, stage};

const RESCUE_CERTIFICATE: &str = "/portal/rescue.der";
const BOARD_CERTIFICATE: &str = "/portal/board.der";
const COMPOSITION: &str = "/portal/composition";
pub async fn run_once(
    config: &Config,
    announce: &str,
) -> Result<EndpointOutcome, Box<dyn Error + Send + Sync>> {
    let arguments = endpoint_arguments(config, announce);
    let child = process::spawn_endpoint(&arguments)?;
    let mut endpoint = EndpointProcess::new(child);
    let started = Instant::now();
    let deadline = config.accept_wait_seconds;
    let mut accepted_reported = false;

    loop {
        if endpoint.accepted.load(Ordering::Acquire) && !accepted_reported {
            accepted_reported = true;
            stage::emit("PORTAL_RESCUE_ACCEPTED=1");
        }
        if let Some(status) = endpoint.status()? {
            let code = status.code().unwrap_or(1);
            let accepted = endpoint.accepted.load(Ordering::Acquire);
            endpoint.finish();
            return Ok(EndpointOutcome {
                status: code,
                accepted,
            });
        }
        if !endpoint.accepted.load(Ordering::Acquire)
            && started.elapsed() >= Duration::from_secs(deadline)
        {
            let accepted = endpoint.accepted.load(Ordering::Acquire);
            endpoint.terminate().await?;
            return Ok(EndpointOutcome {
                status: 124,
                accepted,
            });
        }
        sleep(Duration::from_secs(1)).await;
    }
}

pub(crate) struct EndpointOutcome {
    pub(crate) status: i32,
    pub(crate) accepted: bool,
}

fn endpoint_arguments(config: &Config, announce: &str) -> Vec<String> {
    let mut arguments = vec![config.listen.clone(), RESCUE_CERTIFICATE.to_owned()];
    if config.board_certificate_present {
        arguments.push("--board-certificate".to_owned());
        arguments.push(BOARD_CERTIFICATE.to_owned());
    }
    arguments.push(COMPOSITION.to_owned());
    arguments.push("--announce".to_owned());
    arguments.push(announce.to_owned());
    arguments
}

struct EndpointProcess {
    child: Child,
    accepted: Arc<AtomicBool>,
    readers: Vec<JoinHandle<()>>,
}

impl EndpointProcess {
    fn new(mut child: Child) -> Self {
        let accepted = Arc::new(AtomicBool::new(false));
        let mut readers = Vec::new();
        if let Some(stdout) = child.stdout.take() {
            readers.push(spawn_reader(stdout, Arc::clone(&accepted)));
        }
        if let Some(stderr) = child.stderr.take() {
            readers.push(spawn_reader(stderr, Arc::clone(&accepted)));
        }
        Self {
            child,
            accepted,
            readers,
        }
    }

    fn status(&mut self) -> io::Result<Option<ExitStatus>> {
        self.child.try_wait()
    }

    async fn terminate(&mut self) -> io::Result<()> {
        if self.child.try_wait()?.is_none() {
            self.child.kill().await?;
        }
        let _ = self.child.wait().await;
        self.finish();
        Ok(())
    }

    fn finish(&mut self) {
        for reader in &self.readers {
            reader.abort();
        }
    }
}

fn spawn_reader<R>(reader: R, accepted: Arc<AtomicBool>) -> JoinHandle<()>
where
    R: AsyncRead + Unpin + Send + 'static,
{
    tokio::spawn(async move {
        let mut lines = BufReader::new(reader).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            if line.contains("PORTAL_ENDPOINT_ACCEPTED=1") {
                accepted.store(true, Ordering::Release);
            }
            stage::emit(line);
        }
    })
}
