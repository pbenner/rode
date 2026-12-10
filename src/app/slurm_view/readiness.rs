//! One ready notification for reservations submitted by this window, after a long wait.
use super::*;

const NOTIFY_AFTER: Duration = Duration::from_secs(10);

#[derive(Default)]
pub(super) struct Readiness {
    waiting: HashMap<String, Instant>,
    ready: Vec<(String, String)>,
}

impl Readiness {
    pub(super) fn watch(&mut self, name: String, now: Instant) {
        self.waiting.entry(name).or_insert(now);
    }

    pub(super) fn waiting(&self) -> bool {
        !self.waiting.is_empty()
    }

    pub(super) fn forget(&mut self, name: &str) {
        self.waiting.remove(name);
        self.ready.retain(|(owner, _)| owner != name);
    }

    /// Only successful queue snapshots advance readiness. A reservation can be
    /// absent before salloc publishes it; its owned progress view detects failure.
    pub(super) fn observe(&mut self, snapshot: &slurm::Snapshot, now: Instant) {
        self.waiting.retain(|name, since| {
            let Some(job) = snapshot.jobs.iter().find(|job| &job.name == name) else {
                return true;
            };
            match job.state.as_str() {
                "PENDING" | "CONFIGURING" => true,
                "RUNNING" => {
                    if now.saturating_duration_since(*since) > NOTIFY_AFTER {
                        let nodes = if job.nodes.is_empty() {
                            String::new()
                        } else {
                            format!(" on {}", job.nodes)
                        };
                        self.ready.push((
                            name.clone(),
                            format!("Slurm allocation {} is ready{nodes}.", job.id),
                        ));
                    }
                    false
                }
                _ => false,
            }
        });
    }

    pub(super) fn take_ready(&mut self) -> Vec<String> {
        std::mem::take(&mut self.ready)
            .into_iter()
            .map(|(_, message)| message)
            .collect()
    }
}
