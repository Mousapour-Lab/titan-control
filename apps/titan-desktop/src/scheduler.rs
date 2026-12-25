use crate::{
    provider::{HardwareProvider, create_platform_provider},
    telemetry::TelemetrySnapshot,
};
use std::{
    io,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, SyncSender, TrySendError},
    },
    thread::{self, JoinHandle},
    time::Duration,
};
use tracing::{debug, warn};

pub type LatestSnapshot = Arc<Mutex<Option<Arc<TelemetrySnapshot>>>>;

const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(1);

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
    commands: Option<SyncSender<WorkerCommand>>,
    thread: Option<JoinHandle<()>>,
    finished: Receiver<bool>,
    stop_requested: Arc<AtomicBool>,
}

impl SamplingWorker {
    pub fn start(initial_mode: SamplingMode) -> io::Result<(LatestSnapshot, Self)> {
        Self::start_with_factory(initial_mode, create_platform_provider)
    }

    fn start_with_factory<F>(
        initial_mode: SamplingMode,
        provider_factory: F,
    ) -> io::Result<(LatestSnapshot, Self)>
    where
        F: FnOnce() -> Box<dyn HardwareProvider> + Send + 'static,
    {
        let latest = Arc::new(Mutex::new(None));
        let worker_latest = Arc::clone(&latest);
        let (commands_tx, commands_rx) = mpsc::sync_channel(4);
        let (finished_tx, finished_rx) = mpsc::sync_channel(1);
        let stop_requested = Arc::new(AtomicBool::new(false));
        let worker_stop_requested = Arc::clone(&stop_requested);
        let thread = thread::Builder::new()
            .name("titan-telemetry".to_owned())
            .spawn(move || {
                let mut provider = provider_factory();
                run_worker(
                    worker_latest,
                    commands_rx,
                    initial_mode,
                    provider.as_mut(),
                    worker_stop_requested,
                    finished_tx,
                );
            })?;
        Ok((
            latest,
            Self {
                commands: Some(commands_tx),
                thread: Some(thread),
                finished: finished_rx,
                stop_requested,
            },
        ))
    }

    #[allow(dead_code)]
    pub fn set_mode(&self, mode: SamplingMode) -> Result<(), &'static str> {
        let Some(commands) = self.commands.as_ref() else {
            return Err("telemetry worker has stopped");
        };
        match commands.try_send(WorkerCommand::SetMode(mode)) {
            Ok(()) => Ok(()),
            Err(TrySendError::Full(_)) => Err("telemetry control queue is full"),
            Err(TrySendError::Disconnected(_)) => Err("telemetry worker has stopped"),
        }
    }

    fn shutdown_with_timeout(&mut self, timeout: Duration) {
        let Some(thread) = self.thread.take() else {
            return;
        };

        // The flag lets the worker stop even when the bounded command queue is full.
        self.stop_requested.store(true, Ordering::Release);
        if let Some(commands) = self.commands.take() {
            match commands.try_send(WorkerCommand::Stop) {
                Ok(()) => {}
                Err(TrySendError::Full(_)) => {
                    debug!("telemetry control queue is full; stop flag will wake the worker");
                }
                Err(TrySendError::Disconnected(_)) => {
                    debug!("telemetry worker already stopped");
                }
            }
            // Dropping the only sender closes the channel after queued commands.
        }

        match self.finished.recv_timeout(timeout) {
            Ok(_) | Err(mpsc::RecvTimeoutError::Disconnected) => {
                if thread.join().is_err() {
                    warn!("telemetry worker panicked during shutdown");
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {
                // A vendor call cannot be cancelled safely from another thread. Do not block
                // application shutdown forever; dropping the handle detaches this worker.
                // The process exit terminates any remaining thread on application shutdown.
                warn!(
                    "telemetry provider did not finish within the shutdown timeout; detaching worker"
                );
                drop(thread);
            }
        }
    }

    #[cfg(test)]
    fn wait_finished_for_test(&self, timeout: Duration) -> Result<bool, mpsc::RecvTimeoutError> {
        self.finished.recv_timeout(timeout)
    }
}

impl Drop for SamplingWorker {
    fn drop(&mut self) {
        self.shutdown_with_timeout(SHUTDOWN_TIMEOUT);
    }
}

fn run_worker(
    latest: LatestSnapshot,
    commands: Receiver<WorkerCommand>,
    mut mode: SamplingMode,
    provider: &mut dyn HardwareProvider,
    stop_requested: Arc<AtomicBool>,
    finished: SyncSender<bool>,
) {
    loop {
        if stop_requested.load(Ordering::Acquire) {
            break;
        }

        let sampled_at = std::time::SystemTime::now();
        let snapshot = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            provider.collect(sampled_at)
        }));
        let snapshot = match snapshot {
            Ok(snapshot) => Some(snapshot),
            Err(_) => {
                warn!("telemetry provider panicked; retaining last snapshot and retrying");
                None
            }
        };

        if let Some(snapshot) = snapshot {
            if stop_requested.load(Ordering::Acquire) {
                break;
            }
            match latest.lock() {
                Ok(mut slot) => *slot = Some(Arc::new(snapshot)),
                Err(_) => {
                    warn!("telemetry mailbox lock poisoned; stopping worker");
                    break;
                }
            }
        }

        if stop_requested.load(Ordering::Acquire) {
            break;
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

    // A single completion message lets shutdown wait with a timeout. If the worker
    // panics, dropping this sender wakes shutdown with a disconnected result instead.
    let _ = finished.send(true);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Condvar;
    use std::time::{Instant, SystemTime};

    fn empty_snapshot() -> TelemetrySnapshot {
        TelemetrySnapshot {
            sampled_at: SystemTime::UNIX_EPOCH,
            devices: vec![],
            readings: vec![],
            summary: "test".to_owned(),
        }
    }

    struct ImmediateProvider;

    impl HardwareProvider for ImmediateProvider {
        fn collect(&mut self, _sampled_at: SystemTime) -> TelemetrySnapshot {
            empty_snapshot()
        }
    }

    struct FlakyProvider {
        calls: usize,
        recovered: SyncSender<bool>,
    }

    impl HardwareProvider for FlakyProvider {
        fn collect(&mut self, _sampled_at: SystemTime) -> TelemetrySnapshot {
            self.calls += 1;
            if self.calls == 1 {
                panic!("test provider panic");
            }
            let _ = self.recovered.try_send(true);
            empty_snapshot()
        }
    }

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum ReleaseState {
        Waiting,
        Released,
    }

    struct BlockingProvider {
        entered: SyncSender<bool>,
        release: Arc<(Mutex<ReleaseState>, Condvar)>,
    }

    impl HardwareProvider for BlockingProvider {
        fn collect(&mut self, _sampled_at: SystemTime) -> TelemetrySnapshot {
            let _ = self.entered.try_send(true);
            let (lock, condvar) = &*self.release;
            let mut released = lock.lock().expect("release lock");
            while *released == ReleaseState::Waiting {
                let (guard, timeout) = condvar
                    .wait_timeout(released, Duration::from_secs(3))
                    .expect("release wait");
                released = guard;
                // Do not let a regression hang the test suite forever.
                if timeout.timed_out() && *released == ReleaseState::Waiting {
                    break;
                }
            }
            empty_snapshot()
        }
    }

    #[test]
    fn sampling_intervals_match_the_specification() {
        assert_eq!(SamplingMode::Idle.interval(), Duration::from_secs(10));
        assert_eq!(SamplingMode::Normal.interval(), Duration::from_secs(3));
        assert_eq!(SamplingMode::Gaming.interval(), Duration::from_secs(1));
    }

    #[test]
    fn mailbox_keeps_only_the_latest_snapshot() {
        let latest = Arc::new(Mutex::new(None));
        let timestamp = SystemTime::UNIX_EPOCH;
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
        *latest.lock().expect("mailbox lock") = Some(Arc::new(first));
        *latest.lock().expect("mailbox lock") = Some(Arc::new(second));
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

    #[test]
    fn shutdown_is_idempotent() {
        let (_, mut worker) = SamplingWorker::start_with_factory(
            SamplingMode::Normal,
            || -> Box<dyn HardwareProvider> { Box::new(ImmediateProvider) },
        )
        .expect("test worker starts");

        worker.shutdown_with_timeout(Duration::from_secs(1));
        worker.shutdown_with_timeout(Duration::from_secs(1));
    }

    #[test]
    fn provider_panic_does_not_stop_worker() {
        let (recovered_tx, recovered_rx) = mpsc::sync_channel(1);
        let (_, mut worker) = SamplingWorker::start_with_factory(
            SamplingMode::Gaming,
            move || -> Box<dyn HardwareProvider> {
                Box::new(FlakyProvider {
                    calls: 0,
                    recovered: recovered_tx,
                })
            },
        )
        .expect("test worker starts");

        recovered_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("worker did not recover after provider panic");
        worker.shutdown_with_timeout(Duration::from_secs(1));
    }

    #[test]
    fn shutdown_does_not_wait_for_a_full_queue_or_stuck_provider() {
        let release = Arc::new((Mutex::new(ReleaseState::Waiting), Condvar::new()));
        let worker_release = Arc::clone(&release);
        let (entered_tx, entered_rx) = mpsc::sync_channel(1);
        let (_, mut worker) = SamplingWorker::start_with_factory(
            SamplingMode::Normal,
            move || -> Box<dyn HardwareProvider> {
                Box::new(BlockingProvider {
                    entered: entered_tx,
                    release: worker_release,
                })
            },
        )
        .expect("test worker starts");

        entered_rx
            .recv_timeout(Duration::from_secs(1))
            .expect("provider did not start");
        for _ in 0..4 {
            worker
                .set_mode(SamplingMode::Gaming)
                .expect("control queue has capacity");
        }

        let started = Instant::now();
        worker.shutdown_with_timeout(Duration::from_millis(50));
        assert!(
            started.elapsed() < Duration::from_secs(1),
            "shutdown waited for the provider instead of honoring its timeout"
        );

        // Release the detached test worker so no thread is left running after the test.
        {
            let (lock, condvar) = &*release;
            *lock.lock().expect("release lock") = ReleaseState::Released;
            condvar.notify_all();
        }
        assert!(
            worker
                .wait_finished_for_test(Duration::from_secs(1))
                .expect("worker did not finish after being released")
        );
    }
}
