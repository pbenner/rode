//! Window-owned cleanup survives notebook reparsing, reload and tab removal.
use crate::notebook::kernel::{Event, Kernel};
use std::sync::{Arc, Mutex};

#[derive(Default)]
enum Phase {
    #[default]
    Stopping,
    Failed(String),
    Complete,
}

#[derive(Default)]
struct Status {
    phase: Phase,
    failures: u64,
}

/// Only the cleanup owner can publish progress; sessions receive an observer.
#[derive(Clone, Default)]
pub(super) struct Completion(Arc<Mutex<Status>>);
impl Completion {
    pub(super) fn fail(&self, error: String) {
        let mut status = self.0.lock().unwrap();
        status.failures += 1;
        status.phase = Phase::Failed(error);
    }
    pub(super) fn retry(&self) {
        self.0.lock().unwrap().phase = Phase::Stopping;
    }
    pub(super) fn complete(&self) {
        self.0.lock().unwrap().phase = Phase::Complete;
    }
    fn observe(&self) -> Shutdown {
        Shutdown {
            completion: self.clone(),
            reported: 0,
        }
    }
    fn retryable(&self) -> bool {
        matches!(self.0.lock().unwrap().phase, Phase::Failed(_))
    }
    fn failed(&self) -> bool {
        self.0.lock().unwrap().failures > 0
    }
}

pub(super) enum Progress {
    Waiting,
    Failed(String),
    Complete,
}

/// A session observes the registry's actual status, including retries made after reconnect.
/// Losing the view cannot lose ownership or acknowledge an unfinished shutdown.
pub(super) struct Shutdown {
    completion: Completion,
    reported: u64,
}
impl Shutdown {
    pub(super) fn running(&self) -> bool {
        matches!(self.completion.0.lock().unwrap().phase, Phase::Stopping)
    }
    /// Keep a replacement blocked throughout retries, even before the view sees the failure.
    pub(super) fn failed(&self) -> bool {
        self.completion.failed()
    }
    pub(super) fn error(&self) -> Option<String> {
        match &self.completion.0.lock().unwrap().phase {
            Phase::Failed(error) => Some(error.clone()),
            _ => None,
        }
    }
    pub(super) fn poll(&mut self) -> Option<Progress> {
        let status = self.completion.0.lock().unwrap();
        Some(match &status.phase {
            Phase::Stopping => Progress::Waiting,
            Phase::Failed(error) if self.reported != status.failures => {
                self.reported = status.failures;
                Progress::Failed(error.clone())
            }
            Phase::Failed(_) => return None,
            Phase::Complete => Progress::Complete,
        })
    }
    #[cfg(test)]
    pub(super) fn fixture() -> (Self, Completion) {
        let completion = Completion::default();
        (completion.observe(), completion)
    }
}

struct Stopping {
    kernel: Kernel,
    completion: Completion,
    /// An error may arrive before the current host request has finished draining.
    error: Option<String>,
}

#[derive(Clone, Default)]
/// Shared window-level ownership of kernels whose explicit host shutdown is still pending.
pub(in crate::app) struct Shutdowns(Arc<Mutex<Vec<Stopping>>>);
impl Shutdowns {
    /// Retain shutdown ownership even if the caller drops its status observer.
    pub(super) fn stop(&self, mut kernel: Kernel) -> Shutdown {
        let completion = Completion::default();
        let result = completion.observe();
        kernel.stop();
        if kernel.host_owned() {
            self.0.lock().unwrap().push(Stopping {
                kernel,
                completion,
                error: None,
            });
        } else {
            completion.complete();
        }
        result
    }
    /// Report cleanup ownership that must keep normal application exit waiting.
    pub fn pending(&self) -> bool {
        !self.0.lock().unwrap().is_empty()
    }
    /// Only active attempts need periodic polling; failed ownership stays idle.
    pub fn running(&self) -> bool {
        self.0.lock().unwrap().iter().any(|s| s.kernel.pending())
    }
    pub fn failed(&self) -> bool {
        self.0.lock().unwrap().iter().any(|s| s.completion.failed())
    }
    pub fn retryable(&self) -> bool {
        self.0
            .lock()
            .unwrap()
            .iter()
            .any(|s| s.completion.retryable())
    }
    /// Retry the originally authorized stops on their captured hosts, including closed tabs.
    pub fn retry_failed(&self) {
        for stopping in self.0.lock().unwrap().iter_mut() {
            if stopping.completion.retryable() {
                stopping.error = None;
                stopping.completion.retry();
                stopping.kernel.stop();
            }
        }
    }
    /// Reconnection repairs transport only for matching captured host/project identities.
    pub fn recover(&self, remote: &crate::ssh::Remote) {
        for stopping in self.0.lock().unwrap().iter_mut() {
            if stopping.completion.retryable() && stopping.kernel.recover_shutdown(remote) {
                stopping.error = None;
                stopping.completion.retry();
                stopping.kernel.stop();
            }
        }
    }
    /// Drain cleanup events, release acknowledged kernels and return errors after the tab has gone.
    pub fn poll(&self) -> Vec<String> {
        let mut errors = vec![];
        self.0.lock().unwrap().retain_mut(|stopping| {
            if stopping.completion.retryable() {
                return true;
            }
            for event in stopping.kernel.poll() {
                if let Event::Error(error) = event {
                    stopping.error = Some(error.clone());
                    errors.push(error);
                }
            }
            if stopping.kernel.pending() {
                true
            } else if let Some(error) = stopping.error.take() {
                stopping.completion.fail(error);
                true
            } else {
                stopping.completion.complete();
                false
            }
        });
        errors
    }
}

#[cfg(test)]
mod tests;
