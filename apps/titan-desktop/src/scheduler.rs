use crate::{provider::create_platform_provider, telemetry::TelemetrySnapshot};
use std::{
    io,
    sync::{
        Arc, Mutex,
        mpsc::{self, Receiver, SyncSender, TrySendError},
    },
    thread::{self, JoinHandle},
    time::Duration,
};
use tracing::{debug, warn};

pub type LatestSnapshot = Arc<Mutex<Option<TelemetrySnapshot>>>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
// Idle/Gaming and live mode changes are consumed when game/visibility detection is integrated.
#[allow(dead_code)]
pub enum SamplingMode {
    Idle,
    Normal,
    Gaming,
}

impl SamplingMode {
    pub const fn interval(self) -> Duration {
        match self {
            Self::Idle => Duration::from_secs(10),
            Self::Normal => Duration::from_secs(3),
            Self::Gaming => Duration::from_secs(1),
        }
    }
}

#[derive(Debug)]
enum WorkerCommand {
    SetMode(SamplingMode),
    Stop,
}

pub struct SamplingWorker {
    commands: SyncSender<WorkerCommand>,
    thread: Option<JoinHandle<()>>,
}

impl SamplingWorker {
    pub fn start(initial_mode: SamplingMode) -> io::Result<(LatestSnapshot, Self)> {
        let latest = Arc::new(Mutex::new(None));
        let worker_latest = Arc::clone(&latest);
        let (commands_tx, commands_rx) = mpsc::sync_channel(4);
        let thread = thread::Builder::new()
            .name("titan-telemetry".to_owned())
            .spawn(move || run_worker(worker_latest, commands_rx, initial_mode))?;
        Ok((
            latest,
            Self {
                commands: commands_tx,
                thread: Some(thread),
            },
        ))
    }

    #[allow(dead_code)]
    pub fn set_mode(&self, mode: SamplingMode) -> Result<(), &'static str> {
        match self.commands.try_send(WorkerCommand::SetMode(mode)) {
            Ok(()) => Ok(()),
            Err(TrySendError::Full(_)) => Err("telemetry control queue is full"),
            Err(TrySendError::Disconnected(_)) => Err("telemetry worker has stopped"),
        }
    }
}

impl Drop for SamplingWorker {
    fn drop(&mut self) {
        if let Err(error) = self.commands.send(WorkerCommand::Stop) {
            debug!(%error, "telemetry worker already stopped");
        }
        if let Some(thread) = self.thread.take()
            && thread.join().is_err()
        {
            warn!("telemetry worker panicked during shutdown");
        }
    }
}

fn run_worker(latest: LatestSnapshot, commands: Receiver<WorkerCommand>, mut mode: SamplingMode) {
    let mut provider = create_platform_provider();
    loop {
        let snapshot = provider.collect(std::time::SystemTime::now());
        match latest.lock() {
            Ok(mut slot) => *slot = Some(snapshot),
            Err(_) => {
                warn!("telemetry mailbox lock poisoned; stopping worker");
                break;
            }
        }

        match commands.recv_timeout(mode.interval()) {
            Ok(WorkerCommand::SetMode(next_mode)) => {
                debug!(?mode, ?next_mode, "adaptive sampling mode changed");
                mode = next_mode;
            }
            Ok(WorkerCommand::Stop) | Err(mpsc::RecvTimeoutError::Disconnected) => break,
            Err(mpsc::RecvTimeoutError::Timeout) => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sampling_intervals_match_the_specification() {
        assert_eq!(SamplingMode::Idle.interval(), Duration::from_secs(10));
        assert_eq!(SamplingMode::Normal.interval(), Duration::from_secs(3));
        assert_eq!(SamplingMode::Gaming.interval(), Duration::from_secs(1));
    }

    #[test]
    fn mailbox_keeps_only_the_latest_snapshot() {
        let latest = Arc::new(Mutex::new(None));
        let timestamp = std::time::SystemTime::UNIX_EPOCH;
        let first = TelemetrySnapshot {
            sampled_at: timestamp,
            devices: vec![],
            readings: vec![],
            summary: "first".to_owned(),
        };
        let second = TelemetrySnapshot {
            sampled_at: timestamp,
            devices: vec![],
            readings: vec![],
            summary: "second".to_owned(),
        };
        *latest.lock().expect("mailbox lock") = Some(first);
        *latest.lock().expect("mailbox lock") = Some(second);
        assert_eq!(
            latest
                .lock()
                .expect("mailbox lock")
                .as_ref()
                .unwrap()
                .summary,
            "second"
        );
    }
}
