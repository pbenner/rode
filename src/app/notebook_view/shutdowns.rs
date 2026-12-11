//! Window-owned cleanup survives notebook reparsing, reload and tab removal.
use crate::notebook::kernel::{Event, Kernel};
use std::sync::{Arc, Mutex, mpsc};

struct Stopping {
    kernel: Kernel,
    completed: mpsc::Sender<Result<(), String>>,
    error: Option<String>,
}

#[derive(Clone, Default)]
/// Shared window-level ownership of kernels whose explicit host shutdown is still pending.
pub(in crate::app) struct Shutdowns(Arc<Mutex<Vec<Stopping>>>);
impl Shutdowns {
    /// Retain shutdown ownership even if the caller drops the completion receiver.
    /// Notebook sessions use this reply to gate starts and report shutdown failures.
    pub fn stop(&self, mut kernel: Kernel) -> mpsc::Receiver<Result<(), String>> {
        let (completed, result) = mpsc::channel();
        kernel.stop();
        if kernel.host_owned() {
            self.0.lock().unwrap().push(Stopping {
                kernel,
                completed,
                error: None,
            });
        } else {
            let _ = completed.send(Ok(()));
        }
        result
    }
    /// Report cleanup ownership that must keep normal application exit waiting.
    pub fn pending(&self) -> bool {
        !self.0.lock().unwrap().is_empty()
    }
    /// Drain cleanup events, release acknowledged kernels and return errors after the tab has gone.
    pub fn poll(&self) -> Vec<String> {
        let mut errors = vec![];
        self.0.lock().unwrap().retain_mut(|stopping| {
            for event in stopping.kernel.poll() {
                if let Event::Error(error) = event {
                    stopping.error = Some(error.clone());
                    errors.push(error);
                }
            }
            if stopping.kernel.pending() {
                true
            } else {
                let result = stopping.error.take().map_or(Ok(()), Err);
                let _ = stopping.completed.send(result);
                false
            }
        });
        errors
    }
}

#[cfg(test)]
mod tests;
