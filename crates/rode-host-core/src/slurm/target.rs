//! Execution in one explicitly selected, owned allocation.
use anyhow::Result;
pub use rode_runtime_core::slurm::Target;

/// Host-side launch operations for the shared scheduler target contract.
pub trait TargetExt {
    /// Start a managed model worker over a verified noninteractive boundary.
    fn inference_argv(&self, plan: &crate::sandbox::Plan, python: &str) -> Result<Vec<String>>;
    /// Open a login-shell step without replacing the selected allocation.
    fn terminal_launch(&self, plan: &crate::sandbox::Plan, python: &str) -> Result<super::Launch>;
    /// Start a kernel through a verified compute helper.
    fn notebook_argv(&self, plan: &crate::sandbox::Plan, python: &str) -> Result<Vec<String>>;
    /// Start a debugger through a verified compute helper.
    fn debugger_argv(&self, plan: &crate::sandbox::Plan, python: &str) -> Result<Vec<String>>;
}
impl TargetExt for Target {
    /// Start a managed model worker over the same verified noninteractive boundary.
    fn inference_argv(&self, plan: &crate::sandbox::Plan, python: &str) -> Result<Vec<String>> {
        super::native::argv(self, plan, python, super::native::Runtime::Inference)
    }
    /// Open a new login-shell step in this allocation without owning or replacing it.
    /// A distinct helper entry point makes older helpers fail rather than run a host shell.
    fn terminal_launch(&self, plan: &crate::sandbox::Plan, python: &str) -> Result<super::Launch> {
        let argv = super::native::argv(self, plan, python, super::native::Runtime::Terminal)?;
        Ok(super::Launch {
            job_name: self.name.clone(),
            target: Some(self.clone()),
            argv,
        })
    }
    /// Build a stdio launch; neither the scheduler nor the compute process uses a PTY.
    /// Both bridge and kernel run inside the compute-node sandbox, when active.
    fn notebook_argv(&self, plan: &crate::sandbox::Plan, python: &str) -> Result<Vec<String>> {
        super::native::argv(self, plan, python, super::native::Runtime::Notebook)
    }
    /// Launch the complete debugger coordinator inside the selected allocation.
    fn debugger_argv(&self, plan: &crate::sandbox::Plan, python: &str) -> Result<Vec<String>> {
        super::native::argv(self, plan, python, super::native::Runtime::Debugger)
    }
}
