use std::{
    fs,
    io::Write,
    sync::{mpsc::SyncSender, mpsc::TrySendError, OnceLock},
    thread,
};

use super::boot::{BootJournal, BootJournalEvent, BootStatus, JournalError};

pub fn emit(message: impl AsRef<str>) {
    let message = message.as_ref().to_owned();
    println!("{message}");
    match console_writer().try_send(message) {
        Ok(()) | Err(TrySendError::Disconnected(_)) | Err(TrySendError::Full(_)) => {}
    }
}

fn console_writer() -> &'static SyncSender<String> {
    static WRITER: OnceLock<SyncSender<String>> = OnceLock::new();
    WRITER.get_or_init(|| {
        let (sender, receiver) = std::sync::mpsc::sync_channel(256);
        thread::spawn(move || {
            while let Ok(message) = receiver.recv() {
                for console in ["/dev/tty0", "/dev/ttyS0"] {
                    if let Ok(mut file) = fs::OpenOptions::new().write(true).open(console) {
                        let _ = writeln!(file, "{message}");
                    }
                }
            }
        });
        sender
    })
}

#[derive(Debug, Default)]
pub struct StageJournal;

impl BootJournal for StageJournal {
    fn append(&self, event: BootJournalEvent) -> Result<u64, JournalError> {
        match event {
            BootJournalEvent::StatusChanged(status) => emit(format!(
                "PORTAL_SUPERVISOR_STATUS={}",
                status_marker(status)
            )),
            BootJournalEvent::FailureOccurred(error) => {
                emit(format!("PORTAL_SUPERVISOR_FAILURE={error}"))
            }
            BootJournalEvent::Phase(phase) => {
                if let Some(marker) = phase.marker() {
                    emit(marker);
                }
            }
        }
        Ok(0)
    }
}

const fn status_marker(status: BootStatus) -> &'static str {
    match status {
        BootStatus::Stopped => "stopped",
        BootStatus::Running => "running",
        BootStatus::Completed => "completed",
        BootStatus::Failed => "failed",
    }
}
