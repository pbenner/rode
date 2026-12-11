//! Notebook kernel attachment, execution selection and acknowledged lifetime changes.
use super::*;

/// A pending kernel change retains shutdown ownership through its acknowledgement.
/// Only Restart starts a replacement automatically, using the captured interpreter.
struct KernelChange {
    completed: mpsc::Receiver<Result<(), String>>,
    restart_python: Option<String>,
}

#[derive(Clone, PartialEq)]
pub(super) struct Execution {
    pub(super) target: Option<crate::slurm::Target>,
    pub(super) sandboxed: bool,
}

/// Immutable execution context captured by the editor before starting a kernel.
pub(super) struct Launch {
    pub(super) plan: sandbox::Plan,
    pub(super) remote: Option<Remote>,
    pub(super) python: String,
    pub(super) environment: String,
    pub(super) document: Option<String>,
    pub(super) wake: Arc<dyn Fn() + Send + Sync>,
}

pub(super) enum Change {
    Waiting,
    Restart(String),
    Stopped,
    Failed(String),
}

pub(super) struct Session {
    kernel: Option<Kernel>,
    /// A kernel change belongs to this view; dropping it cancels startup, while shutdown
    /// remains owned by the window until the host acknowledges it.
    kernel_change: Option<KernelChange>,
    shutdowns: Shutdowns,
    pub(super) execution_target: Option<crate::slurm::Target>,
    /// Unselected notebooks follow the project's actual mode until their first launch.
    pub(super) sandboxed: Option<bool>,
    pub(super) pending_execution: Option<Execution>,
    persistent: bool,
    pub(super) environment: String,
    pub(super) kernel_name: String,
}

impl Session {
    pub(super) fn new(kernel_name: String, shutdowns: Shutdowns) -> Self {
        Self {
            kernel: None,
            kernel_change: None,
            shutdowns,
            execution_target: None,
            sandboxed: None,
            pending_execution: None,
            persistent: false,
            environment: String::new(),
            kernel_name,
        }
    }

    pub(super) fn kernel(&self) -> Option<&Kernel> {
        self.kernel.as_ref()
    }
    pub(super) fn kernel_mut(&mut self) -> Option<&mut Kernel> {
        self.kernel.as_mut()
    }
    pub(super) fn changing(&self) -> bool {
        self.kernel_change.is_some()
    }
    pub(super) fn lifetime_pending(&self) -> bool {
        self.changing() || self.close_pending()
    }
    /// Submitted attachment work must acknowledge before closing a tab. Shutdowns
    /// already belong to the window registry, so a stopped view can close freely.
    pub(super) fn close_pending(&self) -> bool {
        self.kernel.as_ref().is_some_and(Kernel::pending)
    }
    pub(super) fn native_id(&self) -> Option<&str> {
        self.kernel.as_ref().and_then(Kernel::native_id)
    }
    pub(super) fn change_status(&self) -> &'static str {
        match &self.kernel_change {
            Some(change) if change.restart_python.is_some() => "Restarting kernel…",
            Some(_) => "Stopping kernel…",
            None => "Not started",
        }
    }
    pub(super) fn start(&mut self, launch: Launch) -> anyhow::Result<()> {
        anyhow::ensure!(
            !self.changing(),
            "Wait for the kernel's pending changes to finish."
        );
        if self.kernel.is_some() {
            return Ok(());
        }
        let plan = self.execution_plan(&launch.plan)?;
        let sandboxed = plan.active;
        anyhow::ensure!(
            !self.persistent || launch.document.is_some(),
            "Save this notebook before enabling persistent execution"
        );
        let kernel = Kernel::start_managed(
            plan,
            launch.remote,
            launch.python,
            self.kernel_name.clone(),
            self.execution_target.clone(),
            launch.document.unwrap_or_default(),
            self.persistent,
            launch.wake,
        )?;
        self.kernel = Some(kernel);
        self.environment = launch.environment;
        self.sandboxed = Some(sandboxed);
        Ok(())
    }
    pub(super) fn attach(
        &mut self,
        plan: sandbox::Plan,
        remote: Option<Remote>,
        info: rode_runtime_core::service::Info,
        environment: String,
        wake: Arc<dyn Fn() + Send + Sync>,
    ) -> anyhow::Result<bool> {
        anyhow::ensure!(
            !self.lifetime_pending(),
            "Wait for the kernel's pending lifetime changes before attaching"
        );
        anyhow::ensure!(
            self.kernel.as_ref().is_none_or(Kernel::persistent),
            "Shut down the current nonpersistent kernel before attaching another"
        );
        let execution = Execution {
            target: info.target.clone(),
            sandboxed: plan.active,
        };
        let kernel = Kernel::attach(plan, remote, info, wake)?;
        Ok(self.adopt(kernel, environment, execution))
    }
    /// Replace the disposable view while retaining host-owned persistent work.
    fn adopt(&mut self, kernel: Kernel, environment: String, execution: Execution) -> bool {
        let previous = self.detach();
        self.environment = environment;
        self.persistent = kernel.persistent();
        self.execution_target = execution.target;
        self.sandboxed = Some(execution.sandboxed);
        self.kernel_name = kernel.name.clone();
        self.kernel = Some(kernel);
        previous
    }
    pub(super) fn restart(&mut self) -> bool {
        if self.lifetime_pending() {
            return false;
        }
        let Some(kernel) = &self.kernel else {
            return false;
        };
        let python = kernel.python_selection().to_owned();
        self.kernel_name = kernel.name.clone();
        self.stop();
        self.kernel_change.as_mut().unwrap().restart_python = Some(python);
        true
    }
    pub(super) fn poll_change(&mut self) -> Option<Change> {
        let change = self.kernel_change.as_ref()?;
        Some(match change.completed.try_recv() {
            Ok(result) => {
                let change = self.kernel_change.take().unwrap();
                match result {
                    Ok(()) => change
                        .restart_python
                        .map_or(Change::Stopped, Change::Restart),
                    Err(error) => Change::Failed(format!(
                        "Kernel {} failed: {error}",
                        if change.restart_python.is_some() {
                            "restart"
                        } else {
                            "shutdown"
                        },
                    )),
                }
            }
            Err(mpsc::TryRecvError::Empty) => Change::Waiting,
            Err(mpsc::TryRecvError::Disconnected) => {
                self.kernel_change = None;
                Change::Failed("Kernel change failed: shutdown acknowledgement was lost.".into())
            }
        })
    }
    pub(super) fn effective_persistent(&self) -> bool {
        self.kernel
            .as_ref()
            .map_or(self.persistent, Kernel::persistent)
    }
    pub(super) fn set_persistent(&mut self, value: bool, saved: bool) -> anyhow::Result<()> {
        anyhow::ensure!(
            !value || saved,
            "Save this notebook before enabling persistence"
        );
        if let Some(kernel) = &mut self.kernel {
            kernel.set_persistent(value)?;
        }
        self.persistent = value;
        Ok(())
    }
    #[cfg(test)]
    pub(super) fn set_kernel_fixture(&mut self, kernel: Kernel) {
        assert!(self.kernel.is_none());
        self.kernel = Some(kernel);
    }

    pub(super) fn execution(&self, project: &sandbox::Plan) -> Execution {
        Execution {
            target: self.execution_target.clone(),
            sandboxed: self.sandboxed.unwrap_or(project.active),
        }
    }
    /// Keep a selected sandbox mandatory; unavailability never launches outside it.
    pub(super) fn execution_plan(&self, project: &sandbox::Plan) -> anyhow::Result<sandbox::Plan> {
        if self.execution(project).sandboxed {
            anyhow::ensure!(
                project.active,
                "Enable the project sandbox in Settings, or choose Outside sandbox for this notebook."
            );
            Ok(project.clone())
        } else {
            Ok(execution::outside_sandbox(project))
        }
    }
    /// Stop the old kernel before admitting work with a different target or mode.
    pub(super) fn set_execution(&mut self, choice: Execution) {
        self.stop();
        self.execution_target = choice.target;
        self.sandboxed = Some(choice.sandboxed);
    }
    /// Transfer shutdown ownership to the window and block new work until it acknowledges.
    /// Repeated stops cancel automatic restart without losing an existing acknowledgement.
    pub(super) fn stop(&mut self) {
        self.pending_execution = None;
        if let Some(change) = &mut self.kernel_change {
            change.restart_python = None;
        } else if let Some(kernel) = self.kernel.take() {
            self.persistent = kernel.persistent();
            self.kernel_change = Some(KernelChange {
                completed: self.shutdowns.stop(kernel),
                restart_python: None,
            });
        }
    }
    /// Release this attachment, retaining persistent host computation; nonpersistent kernels
    /// are handed to the shutdown registry until termination is acknowledged.
    pub(super) fn detach(&mut self) -> bool {
        let attached = self.kernel.is_some();
        if self.kernel.as_ref().is_some_and(Kernel::persistent) {
            self.persistent = true;
            self.kernel = None;
            self.pending_execution = None;
        } else {
            self.stop();
        }
        attached
    }
}
impl Drop for Session {
    fn drop(&mut self) {
        self.detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn execution_changes_keep_shutdown_admission_and_cancel_automatic_restart() {
        let mut session = Session::new("python3".into(), Shutdowns::default());
        let (done, completed) = mpsc::channel();
        session.kernel_change = Some(KernelChange {
            completed,
            restart_python: Some("/captured/python".into()),
        });
        let choice = Execution {
            target: Some(crate::slurm::Target {
                id: "42".into(),
                name: "captured-allocation".into(),
                queue: "squeue".into(),
                runner: "srun".into(),
            }),
            sandboxed: false,
        };
        session.set_execution(choice.clone());
        assert!(session.lifetime_pending());
        assert_eq!(session.change_status(), "Stopping kernel…");
        assert!(session.execution(&sandbox::Plan::default()) == choice);
        assert!(matches!(session.poll_change(), Some(Change::Waiting)));
        let error = session
            .start(Launch {
                plan: sandbox::Plan::default(),
                remote: None,
                python: "off".into(),
                environment: "off".into(),
                document: Some("/captured/notebook.ipynb".into()),
                wake: Arc::new(|| {}),
            })
            .unwrap_err();
        assert!(error.to_string().contains("pending changes"));
        assert!(session.kernel().is_none());
        done.send(Ok(())).unwrap();
        assert!(matches!(session.poll_change(), Some(Change::Stopped)));
        assert!(!session.lifetime_pending());
        assert!(session.poll_change().is_none());
    }

    #[test]
    fn repeated_stop_and_detach_preserve_shutdown_admission_and_cancel_restart() {
        let mut session = Session::new("python3".into(), Shutdowns::default());
        let (done, completed) = mpsc::channel();
        session.kernel_change = Some(KernelChange {
            completed,
            restart_python: Some("/captured/python".into()),
        });
        session.stop();
        session.detach();
        session.stop();
        assert!(session.lifetime_pending());
        assert_eq!(session.change_status(), "Stopping kernel…");
        assert!(matches!(session.poll_change(), Some(Change::Waiting)));
        done.send(Ok(())).unwrap();
        assert!(matches!(session.poll_change(), Some(Change::Stopped)));
        assert!(!session.lifetime_pending());
    }

    #[test]
    fn lost_shutdown_acknowledgement_is_reported_once_and_never_restarts() {
        let mut session = Session::new("python3".into(), Shutdowns::default());
        let (done, completed) = mpsc::channel();
        session.kernel_change = Some(KernelChange {
            completed,
            restart_python: Some("/captured/python".into()),
        });
        drop(done);
        assert!(
            matches!(session.poll_change(), Some(Change::Failed(error)) if error.contains("acknowledgement was lost"))
        );
        assert!(!session.lifetime_pending());
        assert!(session.poll_change().is_none());
        assert!(session.kernel().is_none());
    }
}
